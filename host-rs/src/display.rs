use serde::Serialize;

/// One screen of this computer, as the viewers see it in the display list.
#[derive(Clone, Debug, Default, Serialize)]
pub struct Display {
    pub id: u32,
    pub name: String,
    /// Size in pixels, as captured.
    pub w: i32,
    pub h: i32,
    pub main: bool,
    #[serde(rename = "virtual")]
    pub is_virtual: bool,
    /// Place and size in the desktop arrangement, in the coordinates the
    /// pointer uses, so that a viewer can draw the arrangement.
    pub x: f64,
    pub y: f64,
    pub pw: f64,
    pub ph: f64,
    /// Set on a virtual screen that the computer's own screens show.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub seen: bool,
    /// The platform's own name for the screen, such as \\.\DISPLAY1.
    #[serde(skip)]
    pub dev: String,
}

/// The display with the given id, or the main display when id is 0. None if
/// the display asked for no longer exists.
pub fn find_display(id: u32) -> Option<Display> {
    let all = crate::platform::displays();
    if let Some(d) = all.iter().find(|d| d.id == id) {
        return Some(d.clone());
    }
    if id != 0 {
        return None;
    }
    all.into_iter().find(|d| d.main)
}
