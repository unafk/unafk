//! The user's computers, from Tailscale on this computer. Not written yet.

/// One of the user's computers on the tailnet.
#[derive(Clone, Debug, Default)]
pub struct Computer {
    pub name: String,
    /// Its Tailscale address.
    pub address: String,
    /// "macOS", "linux", "windows", … as Tailscale says it.
    pub os: String,
    pub online: bool,
    /// Whether the unafk host answers there; none until asked.
    pub host: Option<bool>,
    /// Whether SSH answers there; none until asked.
    pub ssh: Option<bool>,
}

/// This user's other computers. Does not contact them: `host` and `ssh` are
/// none.
pub fn computers() -> Result<Vec<Computer>, String> {
    Err("Not built yet.".into())
}

/// Asks one computer whether the host answers there (its `displays`
/// command), and fills in `host`. Takes up to a few seconds.
pub fn probe(c: &mut Computer) {
    c.host = Some(false);
}
