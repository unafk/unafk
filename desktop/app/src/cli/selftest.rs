//! `unafk selftest`: checks that need no host: the stream splitter, key
//! names, step parsing and the JSON lines. `cargo test` runs them too.

use std::time::Instant;

use serde_json::json;
use unafk_core::annexb::Splitter;
use unafk_core::drive::{self, Coord, Step};
use unafk_core::keys::{self, Press};
use unafk_core::metrics::Series;
use unafk_core::sessionlog::json_line;
use unafk_core::tailnet::Computer;
use unafk_core::{StreamHeader, StreamRequest};

/// Every check with whether it passed.
pub fn checks() -> Vec<(String, bool)> {
    let mut out = Vec::new();
    let mut check = |name: &str, ok: bool| out.push((name.to_string(), ok));

    // A stream of: SPS, PPS, key picture in two slices, SEI, then two
    // one-slice pictures, with both start code lengths.
    let units: [&[u8]; 8] = [
        &[0x67, 1, 2, 3], &[0x68, 4, 5],
        &[0x65, 0x88, 9, 9, 9], &[0x65, 0x08, 7, 7],
        &[0x06, 1, 1],
        &[0x41, 0x9A, 5, 5, 0, 0, 3, 1], &[0x41, 0x9B, 6],
        &[0x09, 0xF0],
    ];
    let mut stream = Vec::new();
    for (i, u) in units.iter().enumerate() {
        stream.extend_from_slice(if i % 2 == 0 { &[0, 0, 0, 1] } else { &[0, 0, 1] });
        stream.extend_from_slice(u);
    }
    for chunk in [1, 2, 3, 5, 7, 64, stream.len()] {
        let mut sp = Splitter::new();
        let mut got: Vec<Vec<u8>> = Vec::new();
        let mut next: Vec<(u8, bool)> = Vec::new();
        for piece in stream.chunks(chunk) {
            sp.feed(piece, Instant::now(), |nal, _, kind, first| {
                got.push(nal.to_vec());
                next.push((kind, first));
            });
        }
        // The last unit has nothing after it to end it.
        check(&format!("splitter, {chunk}-byte chunks: units"), got == units[..7]);
        let kinds: Vec<u8> = next.iter().map(|n| n.0).collect();
        check(
            &format!("splitter, {chunk}-byte chunks: what follows"),
            kinds == [8, 5, 5, 6, 1, 1, 9] && next[1].1 && !next[2].1 && next[4].1 && next[5].1,
        );
    }

    check("key: letter", keys::code("a") == Some(29) && keys::code("Z") == Some(54));
    check("key: digit", keys::code("0") == Some(7) && keys::code("9") == Some(16));
    check("key: names", keys::code("enter") == Some(66) && keys::code("f12") == Some(142) && keys::code("nope").is_none());
    let want = vec![
        Press { code: 117, down: true, meta: 0x10000 }, Press { code: 59, down: true, meta: 0x10001 },
        Press { code: 44, down: true, meta: 0x10001 }, Press { code: 44, down: false, meta: 0x10001 },
        Press { code: 59, down: false, meta: 0x10000 }, Press { code: 117, down: false, meta: 0 },
    ];
    check("combo: cmd+shift+p", keys::combo("cmd+shift+p") == Some(want));
    check("combo: lone modifier", keys::combo("super").is_some_and(|c| c.len() == 2));
    check("combo: unknown", keys::combo("cmd+nope").is_none() && keys::combo("p+cmd").is_none() && keys::combo("").is_none());

    let line = json_line(&json!({"t": 1.5, "ev": "x", "b": "a\"b\n", "a": [1, true, 2.25]}));
    check("json: order and escapes", line == "{\"ev\":\"x\",\"t\":1.50,\"a\":[1,true,2.25],\"b\":\"a\\\"b\\n\"}");
    check("json: whole doubles", json_line(&json!(60.0)) == "60" && json_line(&json!(f64::NAN)) == "null");
    let mut s = Series::default();
    (1..=100).for_each(|x| s.add(x as f64));
    check(
        "json: a series",
        json_line(&s.full()) == "{\"avg\":50.50,\"max\":100,\"n\":100,\"p50\":51,\"p95\":96,\"p99\":100}"
            && json_line(&s.short()) == "{\"avg\":50.50,\"max\":100,\"p95\":96}",
    );

    let request = StreamRequest { height: 1080, fps: 30, kbps: 12000, display: 2, cursor: false };
    check("request: line", request.line() == "{\"h\":1080,\"fps\":30,\"kbps\":12000,\"display\":2,\"cursor\":false}");
    let old = serde_json::from_str::<StreamHeader>(r#"{"w":1920,"h":1080,"screen":false}"#).ok();
    let new = serde_json::from_str::<StreamHeader>(r#"{"w":1920,"h":1080,"screen":false,"why":"no monitor","later":1}"#).ok();
    check(
        "header: why",
        old.as_ref().is_some_and(|h| h.screen == Some(false) && h.why.is_none()) && new.is_some_and(|h| h.why.as_deref() == Some("no monitor")),
    );
    let refused = serde_json::from_str::<StreamHeader>(r#"{"error":"paused"}"#).ok();
    check("header: refusal", refused.is_some_and(|h| h.w.is_none() && h.error.as_deref() == Some("paused")));

    let px = |v: f64| Coord { value: v, fraction: false };
    check(
        "step: click",
        drive::parse("click 640 400 right double") == Ok(Step::Click { x: px(640.0), y: px(400.0), button: 1, double: true }),
    );
    check("step: text keeps its spaces", drive::parse("type a  b") == Ok(Step::Type("a  b".into())));
    check("step: key", drive::parse("key ctrl+alt+t").is_ok() && drive::parse("key ctrl+nope").is_err());
    check("step: wait", drive::parse("wait 500") == Ok(Step::Wait(500)) && drive::parse("wait soon").is_err());
    check("step: unknown", drive::parse("jump 1 2").is_err() && drive::parse("move 1").is_err() && drive::parse("shot").is_err());
    check("step: comments", drive::skip("# later") && drive::skip("   ") && !drive::skip("shot a.png"));
    let frac = drive::parse("move 0.5 1.0");
    check(
        "position: pixels and fractions",
        px(640.0).along(1280) == Some(0.5)
            && px(1281.0).along(1280).is_none()
            && matches!(frac, Ok(Step::Move(x, y)) if x.along(1280) == Some(0.5) && y.along(720) == Some(1.0)),
    );

    let mut pc = Computer { name: "a".into(), address: "192.0.2.1".into(), os: "macOS".into(), online: true, host: None, ssh: None };
    let computer = pc.is_computer();
    pc.os = "android".into();
    check("computer: what can run the host", computer && !pc.is_computer());
    out
}

pub fn run() -> i32 {
    let list = checks();
    for (name, ok) in &list {
        println!("{} {name}", if *ok { "ok  " } else { "FAIL" });
    }
    let failures = list.iter().filter(|(_, ok)| !ok).count();
    if failures == 0 {
        println!("all passed");
        0
    } else {
        println!("{failures} failed");
        1
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn selftest() {
        let failed: Vec<String> = super::checks().into_iter().filter(|(_, ok)| !ok).map(|(name, _)| name).collect();
        assert!(failed.is_empty(), "{failed:?}");
    }
}
