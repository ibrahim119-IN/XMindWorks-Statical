//! Display identity: the product name and release year users see in the title
//! row, the window title and the Start page. Display only: the internal version
//! (`OCS_APP_VERSION`, the control-protocol version) and every persisted
//! identifier stay as they are.

/// The product name shown to people.
pub const PRODUCT_NAME: &str = "TYREX CAD";

/// The release year shown after the product name.
pub const DISPLAY_VERSION: &str = "2027";

/// The product name and release year, as the title row shows them.
pub fn product_label() -> String {
    format!("{PRODUCT_NAME} {DISPLAY_VERSION}")
}

/// The window title: the product label, then the drawing name when one is open.
pub fn display_title(drawing: Option<&str>) -> String {
    match drawing {
        Some(name) => format!("{} - {name}", product_label()),
        None => product_label(),
    }
}

/// Upstream online services (help and discussions, the web version, release
/// notes and the issue tracker, the Start page videos and discussions) stay
/// hidden until TYREX sites replace them. The commands keep their ids and say
/// so; nothing is opened. Set this to `true` to show them again.
pub const UPSTREAM_SERVICES_VISIBLE: bool = false;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn product_label_names_the_product_and_year() {
        assert_eq!(product_label(), "TYREX CAD 2027");
    }

    #[test]
    fn display_title_adds_the_drawing_after_a_dash() {
        assert_eq!(display_title(None), "TYREX CAD 2027");
        assert_eq!(display_title(Some("Plan.dwg")), "TYREX CAD 2027 - Plan.dwg");
    }
}
