use crate::modules::IconKind;
pub const ICON: IconKind =
    IconKind::Svg(include_bytes!("../../../assets/icons/snap_underlays.svg"));
/// UOSNAP0: snap to underlays off, the marker drawn as a guide.
pub const OFF_ICON: IconKind =
    IconKind::Svg(include_bytes!("../../../assets/icons/uosnap_off.svg"));
