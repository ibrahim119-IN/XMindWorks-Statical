//! Per-viewport layer properties: VPLAYER and the Layer Manager's VP columns.
//!
//! AutoCAD's storage, as an AutoCAD-made drawing shows it:
//! - VP Freeze: the viewport's frozen-layer list (DXF 331).
//! - New VP Freeze: the layer's "frozen in new viewports" flag (layer flag 2).
//! - VP colour, linetype, lineweight and transparency: one
//!   `ADSK_XREC_LAYER_*_OVR` record per kind in the layer's extension
//!   dictionary, with a viewport marker (335) followed by the value.

use codec::objects::{KnownXRecordKind, XRecordValue};
use codec::types::{Color, Handle, LineWeight, Transparency};

use super::Scene;

/// One per-viewport property that can be overridden on a layer.
#[derive(Debug, Clone, PartialEq)]
pub enum VpLayerValue {
    Color(Color),
    /// Linetype name; it must be loaded in the drawing.
    Linetype(String),
    /// A standard lineweight (never ByLayer, which is a removal).
    LineWeight(LineWeight),
    /// A plot style of the drawing, by name (the ACAD_PLOTSTYLENAME entries).
    PlotStyle(String),
    /// An explicit transparency (never ByLayer, which is a removal).
    Transparency(Transparency),
}

/// A value the Layer Manager's VP columns offer for one layer in one viewport.
/// A choice equal to the layer's own value means no override, so it removes one.
#[derive(Debug, Clone, PartialEq)]
pub enum VpLayerChoice {
    Color(Color),
    /// Linetype name, as the drawing's linetype list names it.
    Linetype(String),
    LineWeight(LineWeight),
    /// Transparency as a whole percent, 0 (opaque) to 90.
    Transparency(i32),
    /// Plot style name of the drawing.
    PlotStyle(String),
}

/// Which override kinds a removal names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VpLayerKind {
    Color,
    Linetype,
    LineWeight,
    Transparency,
    PlotStyle,
}

impl VpLayerKind {
    fn record(self) -> KnownXRecordKind {
        match self {
            VpLayerKind::Color => KnownXRecordKind::LayerViewportColorOverride,
            VpLayerKind::Linetype => KnownXRecordKind::LayerViewportLinetypeOverride,
            VpLayerKind::LineWeight => KnownXRecordKind::LayerViewportLineweightOverride,
            VpLayerKind::Transparency => KnownXRecordKind::LayerViewportAlphaOverride,
            VpLayerKind::PlotStyle => KnownXRecordKind::LayerViewportPlotStyleOverride,
        }
    }
}

impl Scene {
    fn layer_handle_named(&self, name: &str) -> Option<Handle> {
        self.document.layers.get(name).map(|layer| layer.handle)
    }

    /// Set one viewport override on a layer. Refused, with nothing written,
    /// when the layer or linetype is missing or the value cannot be stored.
    pub fn set_layer_viewport_value(
        &mut self,
        layer: &str,
        viewport: Handle,
        value: VpLayerValue,
    ) -> Result<(), String> {
        let layer_handle = self
            .layer_handle_named(layer)
            .ok_or_else(|| format!("VPLAYER: layer \"{layer}\" does not exist."))?;
        let (kind, stored) = match value {
            VpLayerValue::Color(color) => {
                let packed = color
                    .to_layer_override_value()
                    .ok_or_else(|| "VPLAYER: the colour cannot be set in a viewport; use a colour number or RGB.".to_string())?;
                (VpLayerKind::Color, XRecordValue::Int32(packed))
            }
            VpLayerValue::Linetype(name) => {
                let handle = self
                    .document
                    .line_types
                    .iter()
                    .find(|line_type| line_type.name.eq_ignore_ascii_case(&name))
                    .map(|line_type| line_type.handle)
                    .ok_or_else(|| format!("VPLAYER: linetype \"{name}\" is not loaded."))?;
                (VpLayerKind::Linetype, XRecordValue::Handle(handle))
            }
            VpLayerValue::LineWeight(weight) => {
                let value = weight.value();
                if value < 0 {
                    return Err("VPLAYER: lineweight must be a standard value.".to_string());
                }
                (
                    VpLayerKind::LineWeight,
                    XRecordValue::Int32(i32::from(value)),
                )
            }
            VpLayerValue::Transparency(transparency) => {
                let packed = transparency.to_layer_override_value().ok_or_else(|| {
                    "VPLAYER: transparency must be an explicit value.".to_string()
                })?;
                (VpLayerKind::Transparency, XRecordValue::Int32(packed))
            }
            VpLayerValue::PlotStyle(name) => {
                // The style is referenced by its ACAD_PLOTSTYLENAME placeholder.
                let placeholder = self
                    .plot_style_handle(&name)
                    .ok_or_else(|| "Unknown plot style.".to_string())?;
                (VpLayerKind::PlotStyle, XRecordValue::Handle(placeholder))
            }
        };
        if !self
            .document
            .set_layer_viewport_override(layer_handle, kind.record(), viewport, stored)
        {
            return Err(format!(
                "VPLAYER: the override for \"{layer}\" could not be stored."
            ));
        }
        self.resident_wire_sets.borrow_mut().clear();
        self.bump_geometry();
        Ok(())
    }

    /// Apply a Layer Manager VP column choice to one layer in one viewport.
    /// A choice equal to the layer's own value removes the viewport's override
    /// instead of storing a copy of it. Returns whether the override changed.
    pub fn apply_layer_viewport_choice(
        &mut self,
        layer: &str,
        viewport: Handle,
        choice: VpLayerChoice,
    ) -> Result<bool, String> {
        let own = self
            .document
            .layers
            .get(layer)
            .ok_or_else(|| format!("VPLAYER: layer \"{layer}\" does not exist."))?;
        // ByLayer is the viewport's "no override" entry, so it removes one too.
        let own_matches = match &choice {
            VpLayerChoice::Color(color) => own.color == *color,
            VpLayerChoice::Linetype(name) => {
                let own_name = if own.line_type.is_empty() {
                    "Continuous"
                } else {
                    own.line_type.as_str()
                };
                name.eq_ignore_ascii_case("ByLayer") || own_name.eq_ignore_ascii_case(name)
            }
            VpLayerChoice::LineWeight(weight) => {
                *weight == LineWeight::ByLayer || own.line_weight == *weight
            }
            VpLayerChoice::Transparency(percent) => {
                (own.transparency.as_percent() * 100.0).round() as i32 == *percent
            }
            VpLayerChoice::PlotStyle(name) => {
                // The layer's own style is the ACAD_PLOTSTYLENAME entry its plot style
                // handle names; a layer with none plots with Normal.
                let own_name = self
                    .plot_style_entry_name(own.plotstyle_handle)
                    .unwrap_or_else(|| "Normal".to_string());
                own_name.eq_ignore_ascii_case(name)
            }
        };
        let kind = match &choice {
            VpLayerChoice::Color(_) => VpLayerKind::Color,
            VpLayerChoice::Linetype(_) => VpLayerKind::Linetype,
            VpLayerChoice::LineWeight(_) => VpLayerKind::LineWeight,
            VpLayerChoice::Transparency(_) => VpLayerKind::Transparency,
            VpLayerChoice::PlotStyle(_) => VpLayerKind::PlotStyle,
        };
        if own_matches {
            return Ok(self.remove_layer_viewport_values(layer, viewport, &[kind]) > 0);
        }
        let value = match choice {
            VpLayerChoice::Color(color) => VpLayerValue::Color(color),
            VpLayerChoice::Linetype(name) => VpLayerValue::Linetype(name),
            VpLayerChoice::LineWeight(weight) => VpLayerValue::LineWeight(weight),
            VpLayerChoice::Transparency(percent) => VpLayerValue::Transparency(
                Transparency::from_percent(f64::from(percent) / 100.0),
            ),
            VpLayerChoice::PlotStyle(name) => VpLayerValue::PlotStyle(name),
        };
        let before = self.layer_viewport_value(layer, viewport, kind);
        self.set_layer_viewport_value(layer, viewport, value)?;
        Ok(self.layer_viewport_value(layer, viewport, kind) != before)
    }

    /// Remove a layer's viewport overrides of the given kinds in one viewport.
    /// Returns how many were removed.
    pub fn remove_layer_viewport_values(
        &mut self,
        layer: &str,
        viewport: Handle,
        kinds: &[VpLayerKind],
    ) -> usize {
        let Some(layer_handle) = self.layer_handle_named(layer) else {
            return 0;
        };
        let removed = kinds
            .iter()
            .filter(|kind| {
                self.document
                    .remove_layer_viewport_override(layer_handle, kind.record(), viewport)
            })
            .count();
        if removed > 0 {
            self.resident_wire_sets.borrow_mut().clear();
            self.bump_geometry();
        }
        removed
    }

    /// The viewport's override of one kind on a layer, if it has one.
    pub fn layer_viewport_value(
        &self,
        layer: &str,
        viewport: Handle,
        kind: VpLayerKind,
    ) -> Option<XRecordValue> {
        let layer_handle = self.layer_handle_named(layer)?;
        self.document
            .layer_viewport_overrides(layer_handle, kind.record())
            .into_iter()
            .find_map(|(handle, value)| (handle == viewport).then_some(value))
    }

    /// Whether a layer is frozen in new viewports (the New VP Freeze flag).
    pub fn layer_frozen_in_new_viewports(&self, layer: &str) -> Option<bool> {
        self.document
            .layers
            .get(layer)
            .map(|layer| layer.flags.frozen_in_new_viewport)
    }

    /// Set or clear a layer's New VP Freeze flag. Returns false when the layer
    /// does not exist.
    pub fn set_layer_frozen_in_new_viewports(&mut self, layer: &str, frozen: bool) -> bool {
        match self.document.layers.get_mut(layer) {
            Some(entry) => {
                entry.flags.frozen_in_new_viewport = frozen;
                true
            }
            None => false,
        }
    }
}

impl Scene {
    /// VP Freeze (`frozen` true) or thaw one layer in one viewport. Returns
    /// whether the viewport's list changed.
    pub fn set_layer_frozen_in_viewport(
        &mut self,
        layer: &str,
        viewport: Handle,
        frozen: bool,
    ) -> bool {
        let Some(layer_handle) = self.layer_handle_named(layer) else {
            return false;
        };
        let Some(codec::EntityType::Viewport(vp)) = self.document.get_entity_mut(viewport) else {
            return false;
        };
        let before = vp.frozen_layers.len();
        let had = vp.frozen_layers.contains(&layer_handle);
        if frozen && !had {
            vp.frozen_layers.push(layer_handle);
        } else if !frozen {
            vp.frozen_layers.retain(|handle| *handle != layer_handle);
        }
        let changed = vp.frozen_layers.len() != before;
        if changed {
            self.resident_wire_sets.borrow_mut().clear();
            self.bump_geometry();
        }
        changed
    }

    /// Newfrz: create a layer with the New VP Freeze flag and freeze it in each
    /// of `viewports` now. Refuses an existing name, as AutoCAD does.
    pub fn create_layer_frozen_in_viewports(
        &mut self,
        name: &str,
        viewports: &[Handle],
    ) -> Result<(), String> {
        if self.document.layers.get(name).is_some() {
            return Err(format!("Layer \"{name}\" already exists."));
        }
        let handle = self.document.allocate_handle();
        let mut layer = codec::tables::Layer::new(name);
        layer.handle = handle;
        layer.flags.frozen_in_new_viewport = true;
        self.document.layers.add(layer)?;
        for &viewport in viewports {
            if let Some(codec::EntityType::Viewport(vp)) = self.document.get_entity_mut(viewport) {
                if !vp.frozen_layers.contains(&handle) {
                    vp.frozen_layers.push(handle);
                }
            }
        }
        self.resident_wire_sets.borrow_mut().clear();
        self.bump_geometry();
        Ok(())
    }
}

impl Scene {
    /// The drawing's plot style names and their ACAD_PLOTSTYLENAME placeholders.
    /// The table is a dictionary with a default, so both kinds are read.
    pub fn plot_style_names(&self) -> Vec<(String, Handle)> {
        let dictionary = self.document.header.acad_plotstylename_dict_handle;
        match self.document.objects.get(&dictionary) {
            Some(codec::objects::ObjectType::Dictionary(dict)) => dict.entries.clone(),
            Some(codec::objects::ObjectType::DictionaryWithDefault(dict)) => dict.entries.clone(),
            _ => Vec::new(),
        }
    }

    /// The placeholder of a plot style by name (case-insensitive).
    pub fn plot_style_handle(&self, name: &str) -> Option<Handle> {
        self.plot_style_names()
            .into_iter()
            .find(|(entry, _)| entry.eq_ignore_ascii_case(name))
            .map(|(_, handle)| handle)
    }
}

/// What the Layer Manager shows for one layer in one viewport: the viewport's
/// override of each property, or `None` where the layer uses its own.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct VpLayerView {
    pub color: Option<Color>,
    pub linetype: Option<String>,
    pub lineweight: Option<LineWeight>,
    /// Transparency as a whole percent.
    pub transparency: Option<i32>,
    pub plot_style: Option<String>,
}

impl VpLayerView {
    /// True when the viewport overrides at least one property of the layer.
    pub fn any(&self) -> bool {
        self.color.is_some()
            || self.linetype.is_some()
            || self.lineweight.is_some()
            || self.transparency.is_some()
            || self.plot_style.is_some()
    }
}

impl Scene {
    /// The viewport whose overrides the Layer Manager shows: the active one, or
    /// else a selected one (the same rule the status bar uses).
    pub fn layer_panel_viewport(&self) -> Option<Handle> {
        self.explicit_viewport_handle()
    }

    /// The overrides a viewport holds on a layer, decoded the way AutoCAD stores them.
    pub fn layer_viewport_view(&self, layer: &str, viewport: Handle) -> VpLayerView {
        let mut view = VpLayerView::default();
        match self.layer_viewport_value(layer, viewport, VpLayerKind::Color) {
            Some(XRecordValue::Int32(value)) => {
                view.color = Color::from_layer_override_value(value);
            }
            _ => {}
        }
        match self.layer_viewport_value(layer, viewport, VpLayerKind::Linetype) {
            Some(XRecordValue::Handle(handle)) => {
                view.linetype = self
                    .document
                    .line_types
                    .iter()
                    .find(|line_type| line_type.handle == handle)
                    .map(|line_type| line_type.name.clone());
            }
            _ => {}
        }
        match self.layer_viewport_value(layer, viewport, VpLayerKind::LineWeight) {
            Some(XRecordValue::Int32(value)) => {
                view.lineweight = Some(LineWeight::from_value(value as i16));
            }
            _ => {}
        }
        match self.layer_viewport_value(layer, viewport, VpLayerKind::Transparency) {
            Some(XRecordValue::Int32(value)) => {
                let transparency = Transparency::from_alpha_value(value as u32);
                view.transparency = Some((transparency.as_percent() * 100.0).round() as i32);
            }
            _ => {}
        }
        match self.layer_viewport_value(layer, viewport, VpLayerKind::PlotStyle) {
            Some(XRecordValue::Handle(handle)) => {
                view.plot_style = self
                    .plot_style_names()
                    .into_iter()
                    .find(|(_, placeholder)| *placeholder == handle)
                    .map(|(name, _)| name);
            }
            _ => {}
        }
        view
    }
}
