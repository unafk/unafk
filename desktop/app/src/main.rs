//! `unafk`: the Linux and Windows client. With no arguments it opens the
//! window; with a command it is the bench, the script runner or the MCP
//! server.

mod cli;
mod ui;

const USAGE: &str = "usage: unafk                      open the window
       unafk hosts | displays <host> | bench <host> | do <host> STEP… | drive <host> | selftest
       unafk mcp                  MCP server for a coding assistant";

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        None => ui::run(),
        Some("mcp") => unafk_core::mcp::run(),
        Some(_) => match cli::run(&args) {
            Some(code) => std::process::exit(code),
            None => {
                eprintln!("{USAGE}");
                std::process::exit(2);
            }
        },
    }
}
