//! `style` arms and helpers, split out of the original `update.rs` (#mechanical decomposition).

#![allow(unused_imports)]
use super::util::*;
use crate::app::commands::dash_dimstyle::{
    dim_int_range, dim_jog_angle_in_range, dim_length_in_range, dim_length_range_text,
    dimdsep_code, dimdsep_text, DIMDSEP_REFUSAL,
};
use super::{format_size, VIEWCUBE_HIT_SIZE};
use crate::app::helpers::{
    parse_coord, polar_constrain_near, ucs_to_wcs, ucs_z_axis,
    CoordKind,
};
use crate::app::{Message, OpenCADStudio};
use crate::modules::ModuleEvent;
use crate::scene::pick::grip::{find_hit_grip, find_hit_grip_paper, find_hit_grip_rte, GripEdit};
use crate::scene::model::object::GripApply;
use crate::scene::{
    self, hover_id, CubeRegion, Scene, VIEWCUBE_DRAW_PX, VIEWCUBE_PAD, VIEWCUBE_PX,
};
use crate::ui::PropertiesPanel;
use codec::types::Color as AcadColor;
use codec::{EntityType as AcadEntityType, Handle};
use iced::time::Instant;
use iced::{mouse, Point, Task};


impl OpenCADStudio {
    pub(in crate::app) fn mlstyle_mut(
        &mut self,
        tab: usize,
    ) -> Option<&mut codec::objects::MLineStyle> {
        use codec::objects::ObjectType;
        let name = self.mlstyle_selected.clone();
        self.tabs[tab]
            .scene
            .document
            .objects
            .values_mut()
            .find_map(|object| match object {
                ObjectType::MLineStyle(style) if style.name == name => Some(style),
                _ => None,
            })
    }

    pub(in crate::app) fn load_mlstyle_bufs(&mut self, tab: usize) {
        use codec::objects::ObjectType;
        let name = self.mlstyle_selected.clone();
        let Some((description, start_angle, end_angle, fill_color, elements)) = self.tabs[tab]
            .scene
            .document
            .objects
            .values()
            .find_map(|object| match object {
                ObjectType::MLineStyle(style) if style.name == name => Some((
                    style.description.clone(),
                    style.start_angle.to_degrees(),
                    style.end_angle.to_degrees(),
                    style.fill_color.index().unwrap_or(256),
                    style
                        .elements
                        .iter()
                        .map(|element| {
                            [
                                format!("{}", element.offset),
                                element.color.index().unwrap_or(256).to_string(),
                            element.linetype.clone(),
                            ]
                        })
                        .collect::<Vec<_>>(),
                )),
                _ => None,
            })
        else {
            return;
        };
        self.mln_description = description;
        self.mln_start_angle = format!("{start_angle:.4}");
        self.mln_end_angle = format!("{end_angle:.4}");
        self.mln_fill_color = fill_color.to_string();
        self.mln_elements = elements;
    }

    pub(in crate::app) fn stage_mlstyle_bufs(&mut self) {
        let tab = self.active_tab;
        let description = self.mln_description.clone();
        let start_angle = self.mln_start_angle.trim().parse::<f64>().ok();
        let end_angle = self.mln_end_angle.trim().parse::<f64>().ok();
        let fill_color = self.mln_fill_color.trim().parse::<i16>().ok();
        let elements = self.mln_elements.clone();
        if let Some(style) = self.mlstyle_mut(tab) {
            style.description = description;
            if let Some(value) = start_angle {
                style.start_angle = value.to_radians();
            }
            if let Some(value) = end_angle {
                style.end_angle = value.to_radians();
            }
            if let Some(value) = fill_color {
                style.fill_color = codec::types::Color::from_index(value);
            }
            for (element, values) in style.elements.iter_mut().zip(elements) {
                if let Ok(value) = values[0].trim().parse::<f64>() {
                    element.offset = value;
                }
                if let Ok(value) = values[1].trim().parse::<i16>() {
                    element.color = codec::types::Color::from_index(value);
                }
                element.linetype = values[2].clone();
            }
        }
    }

    pub(in crate::app) fn tablestyle_mut(&mut self, tab: usize) -> Option<&mut codec::objects::TableStyle> {
        use codec::objects::ObjectType;
        let name = self.tablestyle_selected.clone();
        self.tabs[tab]
            .scene
            .document
            .objects
            .values_mut()
            .find_map(|o| match o {
                ObjectType::TableStyle(s) if s.name == name => Some(s),
                _ => None,
            })
    }

    /// Mutable access to a table style's cell style by row (0=Data,1=Header,2=Title).

    pub(in crate::app) fn ts_cell_of(
        s: &mut codec::objects::TableStyle,
        row: u8,
    ) -> Option<&mut codec::objects::RowCellStyle> {
        match row {
            0 => Some(&mut s.data_row_style),
            1 => Some(&mut s.header_row_style),
            2 => Some(&mut s.title_row_style),
            _ => None,
        }
    }

    /// Mutable access to a cell's border by index
    /// (0=left 1=right 2=top 3=bottom 4=horizontal-inside 5=vertical-inside).

    pub(in crate::app) fn ts_border_of(
        c: &mut codec::objects::RowCellStyle,
        border: u8,
    ) -> Option<&mut codec::objects::TableCellBorder> {
        match border {
            0 => Some(&mut c.left_border),
            1 => Some(&mut c.right_border),
            2 => Some(&mut c.top_border),
            3 => Some(&mut c.bottom_border),
            4 => Some(&mut c.horizontal_inside_border),
            5 => Some(&mut c.vertical_inside_border),
            _ => None,
        }
    }

    /// Populate margin + per-cell edit buffers from the selected table style.

    pub(in crate::app) fn load_tablestyle_bufs(&mut self, tab: usize) {
        use codec::objects::ObjectType;
        let name = self.tablestyle_selected.clone();
        let Some(s) = self.tabs[tab]
            .scene
            .document
            .objects
            .values()
            .find_map(|o| match o {
                ObjectType::TableStyle(s) if s.name == name => Some(s),
                _ => None,
            })
        else {
            return;
        };
        self.ts_hmargin = format!("{:.4}", s.horizontal_margin);
        self.ts_vmargin = format!("{:.4}", s.vertical_margin);
        self.ts_description = s.description.clone();
        for (r, c) in [&s.data_row_style, &s.header_row_style, &s.title_row_style]
            .into_iter()
            .enumerate()
        {
            self.ts_cell_textstyle[r] = c.text_style_name.clone();
            self.ts_cell_height[r] = format!("{:.4}", c.text_height);
            self.ts_cell_textcolor[r] = c
                .text_color
                .index()
                .map(|v| v.to_string())
                .unwrap_or_default();
            self.ts_cell_fillcolor[r] = c
                .fill_color
                .index()
                .map(|v| v.to_string())
                .unwrap_or_default();
            self.ts_cell_datatype[r] = c.data_type.to_string();
            self.ts_cell_unittype[r] = c.unit_type.to_string();
            self.ts_cell_format[r] = c.format_string.clone();
            let borders = [
                &c.left_border,
                &c.right_border,
                &c.top_border,
                &c.bottom_border,
                &c.horizontal_inside_border,
                &c.vertical_inside_border,
            ];
            for (b, bd) in borders.into_iter().enumerate() {
                self.ts_border_lw[r][b] = bd.line_weight.value().to_string();
                self.ts_border_color[r][b] =
                    bd.color.index().map(|v| v.to_string()).unwrap_or_default();
                self.ts_border_spacing[r][b] = format!("{:.4}", bd.double_line_spacing);
            }
        }
    }

    /// Mutable access to the currently selected multileader style.

    pub(in crate::app) fn mleaderstyle_mut(&mut self, tab: usize) -> Option<&mut codec::objects::MultiLeaderStyle> {
        use codec::objects::ObjectType;
        let name = self.mleaderstyle_selected.clone();
        self.tabs[tab]
            .scene
            .document
            .objects
            .values_mut()
            .find_map(|o| match o {
                ObjectType::MultiLeaderStyle(s) if s.name == name => Some(s),
                _ => None,
            })
    }

    /// Populate all edit buffers from the currently selected multileader style.

    pub(in crate::app) fn load_mleaderstyle_bufs(&mut self, tab: usize) {
        use codec::objects::ObjectType;
        let name = self.mleaderstyle_selected.clone();
        let Some(s) = self.tabs[tab]
            .scene
            .document
            .objects
            .values()
            .find_map(|o| match o {
                ObjectType::MultiLeaderStyle(s) if s.name == name => Some(s),
                _ => None,
            })
        else {
            return;
        };
        self.mls_landing_distance = format!("{:.4}", s.landing_distance);
        self.mls_landing_gap = format!("{:.4}", s.landing_gap);
        self.mls_arrowhead_size = format!("{:.4}", s.arrowhead_size);
        self.mls_text_height = format!("{:.4}", s.text_height);
        self.mls_scale_factor = format!("{:.4}", s.scale_factor);
        self.mls_break_gap = format!("{:.4}", s.break_gap_size);
        self.mls_first_seg_angle = format!("{:.4}", s.first_segment_angle.to_degrees());
        self.mls_second_seg_angle = format!("{:.4}", s.second_segment_angle.to_degrees());
        self.mls_max_points = s.max_leader_points.to_string();
        self.mls_default_text = s.default_text.clone();
        self.mls_line_color = s
            .line_color
            .index()
            .map(|c| c.to_string())
            .unwrap_or_default();
        self.mls_text_color = s
            .text_color
            .index()
            .map(|c| c.to_string())
            .unwrap_or_default();
        self.mls_description = s.description.clone();
        self.mls_align_space = format!("{:.4}", s.align_space);
        self.mls_block_color = s
            .block_content_color
            .index()
            .map(|c| c.to_string())
            .unwrap_or_default();
        self.mls_block_rotation = format!("{:.4}", s.block_content_rotation.to_degrees());
        self.mls_block_scale_x = format!("{:.4}", s.block_content_scale_x);
        self.mls_block_scale_y = format!("{:.4}", s.block_content_scale_y);
        self.mls_block_scale_z = format!("{:.4}", s.block_content_scale_z);
    }

    /// Populate all edit buffers from the currently selected dim style.

    pub(in crate::app) fn load_dimstyle_bufs(&mut self, tab: usize) {
        let doc = &self.tabs[tab].scene.document;
        let Some(ds) = doc.dim_styles.get(&self.dimstyle_selected) else {
            return;
        };
        self.ds_dimdle = format!("{}", ds.dimdle);
        self.ds_dimdli = format!("{}", ds.dimdli);
        self.ds_dimgap = format!("{}", ds.dimgap);
        self.ds_dimexe = format!("{}", ds.dimexe);
        self.ds_dimexo = format!("{}", ds.dimexo);
        self.ds_dimsd1 = ds.dimsd1;
        self.ds_dimsd2 = ds.dimsd2;
        self.ds_dimse1 = ds.dimse1;
        self.ds_dimse2 = ds.dimse2;
        self.ds_dimasz = format!("{}", ds.dimasz);
        self.ds_dimcen = format!("{}", ds.dimcen);
        self.ds_dimtsz = format!("{}", ds.dimtsz);
        self.ds_dimtxt = format!("{}", ds.dimtxt);
        self.ds_dimtxsty = ds.dimtxsty.clone();
        self.ds_dimtad = format!("{}", ds.dimtad);
        self.ds_dimtih = ds.dimtih;
        self.ds_dimtoh = ds.dimtoh;
        self.ds_dimscale = format!("{}", ds.dimscale);
        self.ds_dimlfac = format!("{}", ds.dimlfac);
        self.ds_dimlunit = format!("{}", ds.dimlunit);
        self.ds_dimdec = format!("{}", ds.dimdec);
        self.ds_dimpost = ds.dimpost.clone();
        self.ds_dimtol = ds.dimtol;
        self.ds_dimlim = ds.dimlim;
        self.ds_dimtp = format!("{}", ds.dimtp);
        self.ds_dimtm = format!("{}", ds.dimtm);
        self.ds_dimtdec = format!("{}", ds.dimtdec);
        self.ds_dimtfac = format!("{}", ds.dimtfac);
        self.ds_annotative = ds.annotative;
        self.ds_dimclrd = format!("{}", ds.dimclrd);
        self.ds_dimlwd = format!("{}", ds.dimlwd);
        self.ds_dimclre = format!("{}", ds.dimclre);
        self.ds_dimlwe = format!("{}", ds.dimlwe);
        self.ds_dimfxl = format!("{}", ds.dimfxl);
        self.ds_dimfxlon = ds.dimfxlon;
        self.ds_dimsah = ds.dimsah;
        self.ds_dimarcsym = format!("{}", ds.dimarcsym);
        self.ds_dimjogang = format!("{}", ds.dimjogang.to_degrees());
        self.ds_dimclrt = format!("{}", ds.dimclrt);
        self.ds_dimjust = format!("{}", ds.dimjust);
        self.ds_dimtvp = format!("{}", ds.dimtvp);
        self.ds_dimtfill = format!("{}", ds.dimtfill);
        self.ds_dimtfillclr = format!("{}", ds.dimtfillclr);
        self.ds_dimtxtdirection = ds.dimtxtdirection;
        self.ds_dimatfit = format!("{}", ds.dimatfit);
        self.ds_dimtix = ds.dimtix;
        self.ds_dimsoxd = ds.dimsoxd;
        self.ds_dimtmove = format!("{}", ds.dimtmove);
        self.ds_dimupt = ds.dimupt;
        self.ds_dimtofl = ds.dimtofl;
        self.ds_dimfit = format!("{}", ds.dimfit);
        self.ds_dimdsep = dimdsep_text(ds.dimdsep).to_string();
        self.ds_dimrnd = format!("{}", ds.dimrnd);
        self.ds_dimzin = format!("{}", ds.dimzin);
        self.ds_dimfrac = format!("{}", ds.dimfrac);
        self.ds_dimaunit = format!("{}", ds.dimaunit);
        self.ds_dimadec = format!("{}", ds.dimadec);
        self.ds_dimunit = format!("{}", ds.dimunit);
        self.ds_dimazin = format!("{}", ds.dimazin);
        self.ds_dimalt = ds.dimalt;
        self.ds_dimaltf = format!("{}", ds.dimaltf);
        self.ds_dimaltd = format!("{}", ds.dimaltd);
        self.ds_dimaltu = format!("{}", ds.dimaltu);
        self.ds_dimalttd = format!("{}", ds.dimalttd);
        self.ds_dimaltrnd = format!("{}", ds.dimaltrnd);
        self.ds_dimapost = ds.dimapost.clone();
        self.ds_dimaltz = format!("{}", ds.dimaltz);
        self.ds_dimalttz = format!("{}", ds.dimalttz);
        self.ds_dimtolj = format!("{}", ds.dimtolj);
        self.ds_dimtzin = format!("{}", ds.dimtzin);
    }

    /// Write edit buffers back into the selected dim style document entry.

    pub(in crate::app) fn apply_dimstyle_bufs(&mut self, tab: usize) {
        let doc = &mut self.tabs[tab].scene.document;

        let text_style_handle = doc
            .text_styles
            .get(&self.ds_dimtxsty)
            .map(|style| style.handle)
            .unwrap_or(codec::types::Handle::NULL);
        let Some(ds) = doc.dim_styles.get_mut(&self.dimstyle_selected) else {
            return;
        };
        // A field that does not read keeps its value, and the dialog says which.
        let mut problems: Vec<String> = Vec::new();
        // Each value is checked against the range SETVAR enforces for that variable
        // (CD1-025). A refused value names the field and its range and keeps the
        // stored value, so the style is unchanged for that field.
        macro_rules! set_f64 {
            ($field:ident, $buf:expr) => {{
                let name = stringify!($field).to_uppercase();
                match read_style_number(&$buf) {
                    Some(v) if dim_length_in_range(&name, v) => ds.$field = v,
                    Some(_) => problems.push(format!(
                        "{name} must be {}; kept the previous value.",
                        dim_length_range_text(&name)
                    )),
                    None => {
                        problems.push(format!("{name} must be a number; kept the previous value."))
                    }
                }
            }};
        }
        macro_rules! set_i16 {
            ($field:ident, $buf:expr) => {{
                let name = stringify!($field).to_uppercase();
                let range = dim_int_range(&name);
                match $buf.trim().parse::<i16>() {
                    Ok(v) if range.as_ref().is_none_or(|r| r.contains(&v)) => ds.$field = v,
                    Ok(_) => {
                        if let Some(r) = &range {
                            problems.push(format!(
                                "{name} must be from {} to {}; kept the previous value.",
                                r.start(),
                                r.end()
                            ));
                        }
                    }
                    Err(_) => problems.push(format!(
                        "{name} must be a whole number; kept the previous value."
                    )),
                }
            }};
        }
        set_f64!(dimdle, self.ds_dimdle);
        set_f64!(dimdli, self.ds_dimdli);
        set_f64!(dimgap, self.ds_dimgap);
        set_f64!(dimexe, self.ds_dimexe);
        set_f64!(dimexo, self.ds_dimexo);
        set_f64!(dimasz, self.ds_dimasz);
        set_f64!(dimcen, self.ds_dimcen);
        set_f64!(dimtsz, self.ds_dimtsz);
        set_f64!(dimtxt, self.ds_dimtxt);
        if self.ds_annotative {
            ds.dimscale = 0.0;
            self.ds_dimscale = "0".to_string();
        } else {
            set_f64!(dimscale, self.ds_dimscale);
        }
        set_f64!(dimlfac, self.ds_dimlfac);
        set_f64!(dimtp, self.ds_dimtp);
        set_f64!(dimtm, self.ds_dimtm);
        set_f64!(dimtfac, self.ds_dimtfac);
        set_i16!(dimtad, self.ds_dimtad);
        set_i16!(dimlunit, self.ds_dimlunit);
        set_i16!(dimdec, self.ds_dimdec);
        set_i16!(dimtdec, self.ds_dimtdec);
        ds.dimsd1 = self.ds_dimsd1;
        ds.dimsd2 = self.ds_dimsd2;
        ds.dimse1 = self.ds_dimse1;
        ds.dimse2 = self.ds_dimse2;
        ds.dimtih = self.ds_dimtih;
        ds.dimtoh = self.ds_dimtoh;
        ds.dimtol = self.ds_dimtol;
        ds.dimlim = self.ds_dimlim;
        ds.dimpost = self.ds_dimpost.clone();
        ds.dimtxsty = self.ds_dimtxsty.clone();
        ds.dimtxsty_handle = text_style_handle;
        ds.annotative = self.ds_annotative;
        set_i16!(dimclrd, self.ds_dimclrd);
        set_i16!(dimlwd, self.ds_dimlwd);
        set_i16!(dimclre, self.ds_dimclre);
        set_i16!(dimlwe, self.ds_dimlwe);
        set_f64!(dimfxl, self.ds_dimfxl);
        set_i16!(dimarcsym, self.ds_dimarcsym);
        set_i16!(dimclrt, self.ds_dimclrt);
        set_i16!(dimjust, self.ds_dimjust);
        set_f64!(dimtvp, self.ds_dimtvp);
        set_i16!(dimtfill, self.ds_dimtfill);
        set_i16!(dimtfillclr, self.ds_dimtfillclr);
        set_i16!(dimatfit, self.ds_dimatfit);
        set_i16!(dimtmove, self.ds_dimtmove);
        set_i16!(dimfit, self.ds_dimfit);
        // DIMDSEP takes one typed character (AutoCAD 2027); a blank or longer field is
        // refused and keeps the stored character.
        match dimdsep_code(&self.ds_dimdsep) {
            Some(code) => ds.dimdsep = code,
            None => problems.push(DIMDSEP_REFUSAL.to_string()),
        }
        set_f64!(dimrnd, self.ds_dimrnd);
        set_i16!(dimzin, self.ds_dimzin);
        set_i16!(dimfrac, self.ds_dimfrac);
        set_i16!(dimaunit, self.ds_dimaunit);
        set_i16!(dimadec, self.ds_dimadec);
        set_i16!(dimunit, self.ds_dimunit);
        set_i16!(dimazin, self.ds_dimazin);
        set_f64!(dimaltf, self.ds_dimaltf);
        set_i16!(dimaltd, self.ds_dimaltd);
        set_i16!(dimaltu, self.ds_dimaltu);
        set_i16!(dimalttd, self.ds_dimalttd);
        set_f64!(dimaltrnd, self.ds_dimaltrnd);
        set_i16!(dimaltz, self.ds_dimaltz);
        set_i16!(dimalttz, self.ds_dimalttz);
        set_i16!(dimtolj, self.ds_dimtolj);
        set_i16!(dimtzin, self.ds_dimtzin);
        match read_style_number(&self.ds_dimjogang) {
            Some(v) if dim_jog_angle_in_range(v) => ds.dimjogang = v.to_radians(),
            Some(_) => problems.push(
                "DIMJOGANG must be from 5 to 90 degrees; kept the previous value.".to_string(),
            ),
            None => {
                problems.push("DIMJOGANG must be a number; kept the previous value.".to_string())
            }
        }
        for message in &problems {
            self.command_line.push_error(message);
        }
        ds.dimfxlon = self.ds_dimfxlon;
        ds.dimsah = self.ds_dimsah;
        ds.dimtxtdirection = self.ds_dimtxtdirection;
        ds.dimtix = self.ds_dimtix;
        ds.dimsoxd = self.ds_dimsoxd;
        ds.dimupt = self.ds_dimupt;
        ds.dimtofl = self.ds_dimtofl;
        ds.dimalt = self.ds_dimalt;
        ds.dimapost = self.ds_dimapost.clone();

        // Same reason as a per-dimension edit: every dimension on this style is
        // drawn from a block made under the settings that just changed, so the
        // pictures are stale. Drop them and let each be drawn again. Without
        // this an edit here would move the numbers and leave the drawing alone.
        let edited = self.dimstyle_selected.clone();
        let stale: Vec<codec::Handle> = self.tabs[tab]
            .scene
            .document
            .entities()
            .filter_map(|entity| match entity {
                codec::EntityType::Dimension(dim)
                    if dim.base().style_name.eq_ignore_ascii_case(&edited) =>
                {
                    Some(entity.common().handle)
                }
                _ => None,
            })
            .collect();
        for handle in stale {
            if let Some(codec::EntityType::Dimension(dimension)) =
                self.tabs[tab].scene.document.get_entity_mut(handle)
            {
                crate::entities::dimension::reset_automatic_text_position(dimension.base_mut());
            }
            self.tabs[tab].scene.invalidate_dim_block_recorded(handle);
        }

        self.command_line
            .push_output(crate::tf!("DimStyle '{}' updated.", self.dimstyle_selected).as_ref());
    }

    /// Update a single string buffer field.

    pub(in crate::app) fn apply_ds_edit(&mut self, field: crate::app::DsField, val: String) {
        use crate::app::DsField::*;
        match field {
            Dimdle => self.ds_dimdle = val,
            Dimdli => self.ds_dimdli = val,
            Dimgap => self.ds_dimgap = val,
            Dimexe => self.ds_dimexe = val,
            Dimexo => self.ds_dimexo = val,
            Dimasz => self.ds_dimasz = val,
            Dimcen => self.ds_dimcen = val,
            Dimtsz => self.ds_dimtsz = val,
            Dimtxt => self.ds_dimtxt = val,
            Dimtxsty => self.ds_dimtxsty = val,
            Dimtad => self.ds_dimtad = val,
            Dimscale => self.ds_dimscale = val,
            Dimlfac => self.ds_dimlfac = val,
            Dimlunit => self.ds_dimlunit = val,
            Dimdec => self.ds_dimdec = val,
            Dimpost => self.ds_dimpost = val,
            Dimtp => {
                let symmetrical = self.ds_dimtol
                    && !self.ds_dimlim
                    && self.ds_dimtp.trim() == self.ds_dimtm.trim();
                self.ds_dimtp = val.clone();
                if symmetrical {
                    self.ds_dimtm = val;
                }
            }
            Dimtm => self.ds_dimtm = val,
            Dimtdec => self.ds_dimtdec = val,
            Dimtfac => self.ds_dimtfac = val,
            Dimclrd => self.ds_dimclrd = val,
            Dimlwd => self.ds_dimlwd = val,
            Dimclre => self.ds_dimclre = val,
            Dimlwe => self.ds_dimlwe = val,
            Dimfxl => self.ds_dimfxl = val,
            Dimarcsym => self.ds_dimarcsym = val,
            Dimjogang => self.ds_dimjogang = val,
            Dimclrt => self.ds_dimclrt = val,
            Dimjust => self.ds_dimjust = val,
            Dimtvp => self.ds_dimtvp = val,
            Dimtfill => self.ds_dimtfill = val,
            Dimtfillclr => self.ds_dimtfillclr = val,
            Dimatfit => self.ds_dimatfit = val,
            Dimtmove => self.ds_dimtmove = val,
            Dimfit => self.ds_dimfit = val,
            Dimdsep => self.ds_dimdsep = val,
            Dimrnd => self.ds_dimrnd = val,
            Dimzin => self.ds_dimzin = val,
            Dimfrac => self.ds_dimfrac = val,
            Dimaunit => self.ds_dimaunit = val,
            Dimadec => self.ds_dimadec = val,
            Dimunit => self.ds_dimunit = val,
            Dimazin => self.ds_dimazin = val,
            Dimaltf => self.ds_dimaltf = val,
            Dimaltd => self.ds_dimaltd = val,
            Dimaltu => self.ds_dimaltu = val,
            Dimalttd => self.ds_dimalttd = val,
            Dimaltrnd => self.ds_dimaltrnd = val,
            Dimapost => self.ds_dimapost = val,
            Dimaltz => self.ds_dimaltz = val,
            Dimalttz => self.ds_dimalttz = val,
            Dimtolj => self.ds_dimtolj = val,
            Dimtzin => self.ds_dimtzin = val,
            // Bool fields — no-op for string edit
            _ => {}
        }
    }

    /// Toggle a boolean buffer field.

    pub(in crate::app) fn apply_ds_toggle(&mut self, field: crate::app::DsField) {
        use crate::app::DsField::*;
        match field {
            Dimsd1 => self.ds_dimsd1 = !self.ds_dimsd1,
            Dimsd2 => self.ds_dimsd2 = !self.ds_dimsd2,
            Dimse1 => self.ds_dimse1 = !self.ds_dimse1,
            Dimse2 => self.ds_dimse2 = !self.ds_dimse2,
            Dimtih => self.ds_dimtih = !self.ds_dimtih,
            Dimtoh => self.ds_dimtoh = !self.ds_dimtoh,
            Dimtol => self.ds_dimtol = !self.ds_dimtol,
            Dimlim => self.ds_dimlim = !self.ds_dimlim,
            Annotative => {
                self.ds_annotative = !self.ds_annotative;
                if self.ds_annotative {
                    self.ds_dimscale = "0".to_string();
                }
            }
            Dimfxlon => self.ds_dimfxlon = !self.ds_dimfxlon,
            Dimsah => self.ds_dimsah = !self.ds_dimsah,
            Dimtxtdirection => self.ds_dimtxtdirection = !self.ds_dimtxtdirection,
            Dimtix => self.ds_dimtix = !self.ds_dimtix,
            Dimsoxd => self.ds_dimsoxd = !self.ds_dimsoxd,
            Dimupt => self.ds_dimupt = !self.ds_dimupt,
            Dimtofl => self.ds_dimtofl = !self.ds_dimtofl,
            Dimalt => self.ds_dimalt = !self.ds_dimalt,
            _ => {}
        }
    }

    /// Populate edit buffers from the currently selected text style.

    pub(in crate::app) fn load_textstyle_bufs(&mut self, tab: usize) {
        let doc = &self.tabs[tab].scene.document;
        if let Some(s) = doc.text_styles.get(&self.textstyle_selected) {
            self.textstyle_font = s.font_file.clone();
            self.textstyle_width = format!("{:.4}", s.width_factor);
            self.textstyle_oblique = format!("{:.2}", s.oblique_angle.to_degrees());
            self.textstyle_height = format!("{:.4}", s.height);
            self.textstyle_bigfont = s.big_font_file.clone();
            self.textstyle_ttf = s.true_type_font.clone();
        }
    }

pub(super) fn on_text_style_dialog_open(&mut self) -> Task<Message> {
                let i = self.active_tab;
                let cur = self.tabs[i]
                    .scene
                    .document
                    .header
                    .current_text_style_name
                    .clone();
                let exists = self.tabs[i].scene.document.text_styles.get(&cur).is_some();
                self.textstyle_selected = if exists {
                    cur
                } else {
                    self.tabs[i]
                        .scene
                        .document
                        .text_styles
                        .iter()
                        .next()
                        .map(|s| s.name.clone())
                        .unwrap_or_else(|| "Standard".to_string())
                };
                self.load_textstyle_bufs(i);
                self.active_modal = Some(crate::app::ModalKind::TextStyle);
                self.style_stage_begin();
                Task::none()
    }

    /// Write the editor buffers into the selected text style (staged, no
    /// commit), so edits survive switching to another style as well as Apply.
    pub(super) fn stage_textstyle_bufs(&mut self) {
                let i = self.active_tab;
                let name = self.textstyle_selected.clone();
                let font = self.textstyle_font.clone();
                let width_str = self.textstyle_width.clone();
                let oblique_str = self.textstyle_oblique.clone();
                let height_str = self.textstyle_height.clone();
                let bigfont = self.textstyle_bigfont.clone();
                let ttf = self.textstyle_ttf.clone();
                let mut problems: Vec<String> = Vec::new();
                if let Some(s) = self.tabs[i].scene.document.text_styles.get_mut(&name) {
                    if s.xref_dependent {
                        return;
                    }
                    s.font_file = font;
                    s.big_font_file = bigfont;
                    s.true_type_font = ttf;
                    match checked_style_number("Width factor", &width_str, 0.01..=100.0) {
                        Ok(w) => s.width_factor = w,
                        Err(message) => problems.push(message),
                    }
                    match checked_style_number("Oblique angle", &oblique_str, -85.0..=85.0) {
                        Ok(a) => s.oblique_angle = a.to_radians(),
                        Err(message) => problems.push(message),
                    }
                    match checked_style_number("Height", &height_str, 0.0..=f64::MAX) {
                        Ok(h) => s.height = h,
                        Err(message) => problems.push(message),
                    }
                }
                for message in &problems {
                    self.command_line.push_error(message);
                }
    }

    pub(super) fn on_text_style_apply(&mut self) -> Task<Message> {
                self.stage_textstyle_bufs();
                self.style_stage_commit();
                Task::none()
    }

    /// The table style margins as typed. A margin that does not read is named and its
    /// stored value is kept by the caller (UI1-006).
    pub(super) fn read_table_style_margins(&mut self) -> (Option<f64>, Option<f64>) {
        let mut problems: Vec<String> = Vec::new();
        let horizontal = read_style_f64("Horizontal margin", &self.ts_hmargin, &mut problems);
        let vertical = read_style_f64("Vertical margin", &self.ts_vmargin, &mut problems);
        for message in &problems {
            self.command_line.push_error(message);
        }
        (horizontal, vertical)
    }

    pub(super) fn on_table_style_cell_apply(&mut self, row: u8) -> Task<Message> {
                let i = self.active_tab;
                let r = row as usize;
                if r >= 3 {
                    return Task::none();
                }
                // A cell field that does not read keeps its stored value and is named (UI1-006).
                const ROWS: [&str; 3] = ["Data", "Header", "Title"];
                const BORDERS: [&str; 6] = [
                    "left",
                    "right",
                    "top",
                    "bottom",
                    "horizontal inside",
                    "vertical inside",
                ];
                let row_name = ROWS[r];
                let mut problems: Vec<String> = Vec::new();
                let ts = self.ts_cell_textstyle[r].trim().to_string();
                let height = read_style_f64(
                    &format!("{row_name} row text height"),
                    &self.ts_cell_height[r],
                    &mut problems,
                );
                let tc = read_style_whole::<i16>(
                    &format!("{row_name} row text colour"),
                    &self.ts_cell_textcolor[r],
                    &mut problems,
                );
                let fc = read_style_whole::<i16>(
                    &format!("{row_name} row fill colour"),
                    &self.ts_cell_fillcolor[r],
                    &mut problems,
                );
                let dtype = read_style_whole::<i32>(
                    &format!("{row_name} row data type"),
                    &self.ts_cell_datatype[r],
                    &mut problems,
                );
                let utype = read_style_whole::<i32>(
                    &format!("{row_name} row unit type"),
                    &self.ts_cell_unittype[r],
                    &mut problems,
                );
                let fmt = self.ts_cell_format[r].clone();
                // Per-border numeric edits for this cell.
                let border_vals: [(Option<i16>, Option<i16>, Option<f64>); 6] =
                    std::array::from_fn(|b| {
                        let side = BORDERS[b];
                        (
                            read_style_whole::<i16>(
                                &format!("{row_name} row {side} border line weight"),
                                &self.ts_border_lw[r][b],
                                &mut problems,
                            ),
                            read_style_whole::<i16>(
                                &format!("{row_name} row {side} border colour"),
                                &self.ts_border_color[r][b],
                                &mut problems,
                            ),
                            read_style_f64(
                                &format!("{row_name} row {side} border double line spacing"),
                                &self.ts_border_spacing[r][b],
                                &mut problems,
                            ),
                        )
                    });
                for message in &problems {
                    self.command_line.push_error(message);
                }
                if let Some(c) = self
                    .tablestyle_mut(i)
                    .and_then(|s| Self::ts_cell_of(s, row))
                {
                    if !ts.is_empty() {
                        c.text_style_name = ts;
                    }
                    if let Some(h) = height {
                        c.text_height = h;
                    }
                    if let Some(v) = tc {
                        c.text_color = codec::types::Color::from_index(v);
                    }
                    if let Some(v) = fc {
                        c.fill_color = codec::types::Color::from_index(v);
                    }
                    if let Some(v) = dtype {
                        c.data_type = v;
                    }
                    if let Some(v) = utype {
                        c.unit_type = v;
                    }
                    c.format_string = fmt;
                    for (b, (lw, color, spacing)) in border_vals.into_iter().enumerate() {
                        if let Some(bd) = Self::ts_border_of(c, b as u8) {
                            if let Some(v) = lw {
                                bd.line_weight = codec::types::LineWeight::from_value(v);
                            }
                            if let Some(v) = color {
                                bd.color = codec::types::Color::from_index(v);
                            }
                            if let Some(v) = spacing {
                                bd.double_line_spacing = v;
                            }
                        }
                    }
                }
                Task::none()
    }

    pub(super) fn on_ml_style_dialog_open(&mut self) -> Task<Message> {
                use codec::objects::ObjectType;
                let i = self.active_tab;
                let cur = self.tabs[i].scene.document.header.multiline_style.clone();
                let exists = self.tabs[i]
                    .scene
                    .document
                    .objects
                    .values()
                    .any(|o| matches!(o, ObjectType::MLineStyle(s) if s.name == cur));
                self.mlstyle_selected = if exists {
                    cur
                } else {
                    self.tabs[i]
                        .scene
                        .document
                        .objects
                        .values()
                        .find_map(|o| {
                            if let ObjectType::MLineStyle(s) = o {
                                Some(s.name.clone())
                            } else {
                                None
                            }
                        })
                        .unwrap_or_else(|| "Standard".to_string())
                };
                self.active_modal = Some(crate::app::ModalKind::MlStyle);
                self.load_mlstyle_bufs(i);
                self.style_stage_begin();
                Task::none()
    }

    pub(super) fn on_mleader_style_dialog_open(&mut self) -> Task<Message> {
                use codec::objects::ObjectType;
                let i = self.active_tab;
                let cur = self.tabs[i].active_mleader_style.clone();
                let exists = self.tabs[i]
                    .scene
                    .document
                    .objects
                    .values()
                    .any(|o| matches!(o, ObjectType::MultiLeaderStyle(s) if s.name == cur));
                self.mleaderstyle_selected = if exists {
                    cur
                } else {
                    self.tabs[i]
                        .scene
                        .document
                        .objects
                        .values()
                        .find_map(|o| {
                            if let ObjectType::MultiLeaderStyle(s) = o {
                                Some(s.name.clone())
                            } else {
                                None
                            }
                        })
                        .unwrap_or_else(|| "Standard".to_string())
                };
                self.load_mleaderstyle_bufs(i);
                self.active_modal = Some(crate::app::ModalKind::MLeaderStyle);
                self.style_stage_begin();
                Task::none()
    }

    pub(super) fn on_mleader_style_dialog_set_current(&mut self) -> Task<Message> {
                use codec::objects::ObjectType;
                let i = self.active_tab;
                let name = self.mleaderstyle_selected.clone();
                let exists = self.tabs[i]
                    .scene
                    .document
                    .objects
                    .values()
                    .any(|o| matches!(o, ObjectType::MultiLeaderStyle(s) if s.name == name));
                if exists {
                    // Staged: header field is the round-trip source of truth
                    // ($CMLEADERSTYLE); the ribbon/tab mirror it.
                    self.tabs[i]
                        .scene
                        .document
                        .header
                        .current_mleader_style_name = name.clone();
                    self.tabs[i].active_mleader_style = name.clone();
                    self.ribbon.active_mleader_style = name.clone();
                    self.command_line
                        .push_output(crate::tf!("Current multileader style: {}", name).as_ref());
                }
                Task::none()
    }

    pub(super) fn on_mleader_style_edit(&mut self, field: &'static str, value: String) -> Task<Message> {
                self.mls_color_open = None;
                match field {
                    "landing_distance" => self.mls_landing_distance = value,
                    "landing_gap" => self.mls_landing_gap = value,
                    "arrowhead_size" => self.mls_arrowhead_size = value,
                    "text_height" => self.mls_text_height = value,
                    "scale_factor" => self.mls_scale_factor = value,
                    "break_gap" => self.mls_break_gap = value,
                    "first_seg_angle" => self.mls_first_seg_angle = value,
                    "second_seg_angle" => self.mls_second_seg_angle = value,
                    "max_points" => self.mls_max_points = value,
                    "default_text" => self.mls_default_text = value,
                    "line_color" => self.mls_line_color = value,
                    "text_color" => self.mls_text_color = value,
                    "description" => self.mls_description = value,
                    "align_space" => self.mls_align_space = value,
                    "block_color" => self.mls_block_color = value,
                    "block_rotation" => self.mls_block_rotation = value,
                    "block_scale_x" => self.mls_block_scale_x = value,
                    "block_scale_y" => self.mls_block_scale_y = value,
                    "block_scale_z" => self.mls_block_scale_z = value,
                    _ => {}
                }
                Task::none()
    }

    pub(super) fn on_mleader_style_set_enum(&mut self, field: &'static str, value: String) -> Task<Message> {
                use codec::objects::{
                    BlockContentConnectionType, LeaderContentType, LeaderDrawOrderType,
                    MultiLeaderDrawOrderType, MultiLeaderPathType, TextAlignmentType,
                    TextAngleType, TextAttachmentDirectionType, TextAttachmentType,
                };
                // Parse a TextAttachmentType from its debug name.
                fn parse_att(v: &str) -> TextAttachmentType {
                    match v {
                        "TopOfTopLine" => TextAttachmentType::TopOfTopLine,
                        "MiddleOfText" => TextAttachmentType::MiddleOfText,
                        "MiddleOfBottomLine" => TextAttachmentType::MiddleOfBottomLine,
                        "BottomOfBottomLine" => TextAttachmentType::BottomOfBottomLine,
                        "BottomLine" => TextAttachmentType::BottomLine,
                        "BottomOfTopLineUnderlineBottomLine" => {
                            TextAttachmentType::BottomOfTopLineUnderlineBottomLine
                        }
                        "BottomOfTopLineUnderlineTopLine" => {
                            TextAttachmentType::BottomOfTopLineUnderlineTopLine
                        }
                        "BottomOfTopLineUnderlineAll" => {
                            TextAttachmentType::BottomOfTopLineUnderlineAll
                        }
                        "CenterOfText" => TextAttachmentType::CenterOfText,
                        "CenterOfTextOverline" => TextAttachmentType::CenterOfTextOverline,
                        _ => TextAttachmentType::MiddleOfTopLine,
                    }
                }
                let i = self.active_tab;
                if let Some(s) = self.mleaderstyle_mut(i) {
                    match field {
                        "path_type" => {
                            s.path_type = match value.as_str() {
                                "Invisible" => MultiLeaderPathType::Invisible,
                                "Spline" => MultiLeaderPathType::Spline,
                                _ => MultiLeaderPathType::StraightLineSegments,
                            };
                        }
                        "content_type" => {
                            s.content_type = match value.as_str() {
                                "None" => LeaderContentType::None,
                                "Block" => LeaderContentType::Block,
                                "Tolerance" => LeaderContentType::Tolerance,
                                _ => LeaderContentType::MText,
                            };
                        }
                        "text_angle_type" => {
                            s.text_angle_type = match value.as_str() {
                                "ParallelToLastLeaderLine" => {
                                    TextAngleType::ParallelToLastLeaderLine
                                }
                                "Optimized" => TextAngleType::Optimized,
                                _ => TextAngleType::Horizontal,
                            };
                        }
                        "text_alignment" => {
                            s.text_alignment = match value.as_str() {
                                "Center" => TextAlignmentType::Center,
                                "Right" => TextAlignmentType::Right,
                                _ => TextAlignmentType::Left,
                            };
                        }
                        "text_left_attachment" => s.text_left_attachment = parse_att(&value),
                        "text_right_attachment" => s.text_right_attachment = parse_att(&value),
                        "text_top_attachment" => s.text_top_attachment = parse_att(&value),
                        "text_bottom_attachment" => s.text_bottom_attachment = parse_att(&value),
                        "text_attachment_direction" => {
                            s.text_attachment_direction = match value.as_str() {
                                "Vertical" => TextAttachmentDirectionType::Vertical,
                                _ => TextAttachmentDirectionType::Horizontal,
                            };
                        }
                        "block_content_connection" => {
                            s.block_content_connection = match value.as_str() {
                                "BasePoint" => BlockContentConnectionType::BasePoint,
                                _ => BlockContentConnectionType::BlockExtents,
                            };
                        }
                        "leader_draw_order" => {
                            s.leader_draw_order = match value.as_str() {
                                "LeaderTailFirst" => LeaderDrawOrderType::LeaderTailFirst,
                                _ => LeaderDrawOrderType::LeaderHeadFirst,
                            };
                        }
                        "multileader_draw_order" => {
                            s.multileader_draw_order = match value.as_str() {
                                "LeaderFirst" => MultiLeaderDrawOrderType::LeaderFirst,
                                _ => MultiLeaderDrawOrderType::ContentFirst,
                            };
                        }
                        _ => {}
                    }
                }
                Task::none()
    }

    pub(super) fn on_mleader_style_set_handle(&mut self, field: &'static str, value: String) -> Task<Message> {
                let i = self.active_tab;
                let doc = &self.tabs[i].scene.document;
                let handle: Option<codec::types::Handle> = if value == "None"
                    || value == "ByBlock"
                    || value == "Closed filled"
                {
                    None
                } else {
                    match field {
                        "line_type_handle" => doc
                            .line_types
                            .iter()
                            .find(|lt| lt.name == value)
                            .map(|lt| lt.handle),
                        "text_style_handle" => doc
                            .text_styles
                            .iter()
                            .find(|t| t.name == value)
                            .map(|t| t.handle),
                        "arrowhead_handle" | "block_content_handle" => doc
                            .block_records
                            .iter()
                            .find(|b| b.name == value)
                            .map(|b| b.handle),
                        _ => None,
                    }
                };
                if let Some(s) = self.mleaderstyle_mut(i) {
                    match field {
                        "line_type_handle" => s.line_type_handle = handle,
                        "text_style_handle" => s.text_style_handle = handle,
                        "arrowhead_handle" => s.arrowhead_handle = handle,
                        "block_content_handle" => s.block_content_handle = handle,
                        _ => {}
                    }
                }
                Task::none()
    }

    /// Write the editor buffers into the selected multileader style (staged, no
    /// commit), so edits survive switching to another style as well as Apply.
    pub(super) fn stage_mleaderstyle_bufs(&mut self) {
                let i = self.active_tab;
                // A field that does not read keeps its stored value, and is named.
                let mut problems: Vec<String> = Vec::new();
                let (ld, lg, asz, th, sf, bg, fsa, ssa, mp, dt, lc, tc) = (
                    read_style_f64("Landing distance", &self.mls_landing_distance, &mut problems),
                    read_style_f64("Landing gap", &self.mls_landing_gap, &mut problems),
                    read_style_f64("Arrowhead size", &self.mls_arrowhead_size, &mut problems),
                    read_style_f64("Text height", &self.mls_text_height, &mut problems),
                    read_style_f64("Scale factor", &self.mls_scale_factor, &mut problems),
                    read_style_f64("Break gap", &self.mls_break_gap, &mut problems),
                    read_style_f64("First segment angle", &self.mls_first_seg_angle, &mut problems),
                    read_style_f64("Second segment angle", &self.mls_second_seg_angle, &mut problems),
                    read_style_whole::<i32>("Maximum leader points", &self.mls_max_points, &mut problems),
                    self.mls_default_text.clone(),
                    read_style_whole::<i16>("Leader line color", &self.mls_line_color, &mut problems),
                    read_style_whole::<i16>("Leader text color", &self.mls_text_color, &mut problems),
                );
                let desc = self.mls_description.clone();
                let align = read_style_f64("Align space", &self.mls_align_space, &mut problems);
                let bclr = read_style_whole::<i16>("Block color", &self.mls_block_color, &mut problems);
                let brot = read_style_f64("Block rotation", &self.mls_block_rotation, &mut problems);
                let bsx = read_style_f64("Block scale X", &self.mls_block_scale_x, &mut problems);
                let bsy = read_style_f64("Block scale Y", &self.mls_block_scale_y, &mut problems);
                let bsz = read_style_f64("Block scale Z", &self.mls_block_scale_z, &mut problems);
                for message in &problems {
                    self.command_line.push_error(message);
                }
                if let Some(s) = self.mleaderstyle_mut(i) {
                    if let Some(v) = ld {
                        s.landing_distance = v;
                    }
                    if let Some(v) = lg {
                        s.landing_gap = v;
                    }
                    if let Some(v) = asz {
                        s.arrowhead_size = v;
                    }
                    if let Some(v) = th {
                        s.text_height = v;
                    }
                    if let Some(v) = sf {
                        s.scale_factor = v;
                    }
                    if let Some(v) = bg {
                        s.break_gap_size = v;
                    }
                    if let Some(v) = fsa {
                        s.first_segment_angle = v.to_radians();
                    }
                    if let Some(v) = ssa {
                        s.second_segment_angle = v.to_radians();
                    }
                    if let Some(v) = mp {
                        s.max_leader_points = v;
                    }
                    s.default_text = dt;
                    if let Some(v) = lc {
                        s.line_color = codec::types::Color::from_index(v);
                    }
                    if let Some(v) = tc {
                        s.text_color = codec::types::Color::from_index(v);
                    }
                    s.description = desc;
                    if let Some(v) = align {
                        s.align_space = v;
                    }
                    if let Some(v) = bclr {
                        s.block_content_color = codec::types::Color::from_index(v);
                    }
                    if let Some(v) = brot {
                        s.block_content_rotation = v.to_radians();
                    }
                    if let Some(v) = bsx {
                        s.block_content_scale_x = v;
                    }
                    if let Some(v) = bsy {
                        s.block_content_scale_y = v;
                    }
                    if let Some(v) = bsz {
                        s.block_content_scale_z = v;
                    }
                }
    }

    pub(super) fn on_mleader_style_apply(&mut self) -> Task<Message> {
                self.stage_mleaderstyle_bufs();
                self.style_stage_commit();
                Task::none()
    }

    pub(super) fn on_dim_style_dialog_open(&mut self) -> Task<Message> {
                let i = self.active_tab;
                // Pick the document's current dim style or "Standard".
                let cur = self.tabs[i]
                    .scene
                    .document
                    .header
                    .current_dimstyle_name
                    .clone();
                let selected = if self.tabs[i].scene.document.dim_styles.get(&cur).is_some() {
                    cur
                } else {
                    self.tabs[i]
                        .scene
                        .document
                        .dim_styles
                        .iter()
                        .next()
                        .map(|s| s.name.clone())
                        .unwrap_or_else(|| "Standard".to_string())
                };
                self.dimstyle_selected = selected.clone();
                self.dimstyle_compare = self.tabs[i]
                    .scene
                    .document
                    .dim_styles
                    .iter()
                    .map(|style| style.name.clone())
                    .find(|name| !name.eq_ignore_ascii_case(&selected))
                    .unwrap_or_default();
                self.load_dimstyle_bufs(i);
                self.active_modal = Some(crate::app::ModalKind::DimStyle);
                self.style_stage_begin();
                Task::none()
    }

    pub(super) fn on_color_window_pick(&mut self, color: codec::types::Color) -> Task<Message> {
                if matches!(
                    self.color_pick_target.as_ref().map(|(target, _)| target),
                    Some(crate::app::ColorPickTarget::PlotStyle)
                ) {
                    self.color_pick_target = None;

                    let rgb = match color {
                        codec::types::Color::Rgb { r, g, b } => Some((r, g, b)),
                        codec::types::Color::Index(index) => {
                            codec::types::aci_table::aci_to_rgb(index)
                        }
                        _ => None,
                    };

                    if let Some((r, g, b)) = rgb {
                        self.ps_color_buf = format!("#{r:02X}{g:02X}{b:02X}");
                    }

                    return self.on_plot_style_panel_apply();
                }
                let s = crate::ui::color_select::color_to_aci_string(color);
                let edit = match self.color_pick_target.take().map(|(target, _)| target) {
                    Some(crate::app::ColorPickTarget::DimStyle(f)) => Some(Message::DsEdit(f, s)),
                    Some(crate::app::ColorPickTarget::MLeader(f)) => {
                        Some(Message::MLeaderStyleEdit { field: f, value: s })
                    }
                    Some(crate::app::ColorPickTarget::Table(r, f)) => {
                        Some(Message::TableStyleCellEdit {
                            row: r,
                            field: f,
                            value: s,
                        })
                    }
                    Some(crate::app::ColorPickTarget::Properties) => {
                        Some(Message::PropColorChanged(color))
                    }
                    Some(crate::app::ColorPickTarget::PropertiesBg) => {
                        Some(Message::PropBgColorChanged(color))
                    }
                    Some(crate::app::ColorPickTarget::PropertiesField(field)) => {
                        Some(Message::PropColorFieldChanged { field, color })
                    }
                    Some(crate::app::ColorPickTarget::MText) => {
                        Some(Message::MTextColorChanged(color))
                    }
                    Some(crate::app::ColorPickTarget::Ribbon) => {
                        Some(Message::RibbonColorChanged(color))
                    }
                    // The Hatch tabs take the picked colour as the colour prompt's answer.
                    Some(crate::app::ColorPickTarget::HatchColour) => {
                        crate::modules::draw::draw::hatch::panel::colour_answer(&color).map(
                            |answer| Message::HatchPanelControl(
                                crate::modules::draw::draw::hatch::panel::HatchControl::Colour(answer),
                            ),
                        )
                    }
                    Some(crate::app::ColorPickTarget::HatchBackground) => {
                        crate::modules::draw::draw::hatch::panel::colour_answer(&color).map(
                            |answer| Message::HatchPanelControl(
                                crate::modules::draw::draw::hatch::panel::HatchControl::Background(answer),
                            ),
                        )
                    }
                    Some(crate::app::ColorPickTarget::HatchGradientColour(second)) => {
                        crate::modules::draw::draw::hatch::panel::colour_answer(&color).map(
                            |answer| Message::HatchPanelControl(
                                crate::modules::draw::draw::hatch::panel::HatchControl::GradientColour {
                                    second,
                                    answer,
                                },
                            ),
                        )
                    }
                    Some(crate::app::ColorPickTarget::Layer(name)) => {
                        let i = self.active_tab;
                        match self.layer_panel_index(i, &name) {
                            Some(idx) => {
                                self.tabs[i].layers.selected = Some(idx);
                                Some(Message::LayerColorSet(color))
                            }
                            None => None,
                        }
                    }
                    Some(crate::app::ColorPickTarget::LayerViewport(name)) => {
                        let i = self.active_tab;
                        match self.layer_panel_index(i, &name) {
                            Some(idx) => {
                                self.tabs[i].layers.selected = Some(idx);
                                Some(Message::LayerVpColorSet(color))
                            }
                            None => None,
                        }
                    }
                    Some(crate::app::ColorPickTarget::LayerState(idx)) => {
                        Some(Message::LayerStateEditorLayerColor(idx, color))
                    }
                    Some(crate::app::ColorPickTarget::PlotStyle) => None,
                    None => None,
                };
                if let Some(m) = edit {
                    self.update(m)
                } else {
                    Task::none()
                }
    }

    pub(super) fn on_ds_set_handle(&mut self, field: &'static str, value: String) -> Task<Message> {
                let i = self.active_tab;
                let name = self.dimstyle_selected.clone();
                let is_lt = matches!(
                    field,
                    "dimltex_handle" | "dimltex1_handle" | "dimltex2_handle"
                );
                let doc = &self.tabs[i].scene.document;
                let handle = if value == "Default" || value == "ByBlock" {
                    codec::types::Handle::NULL
                } else if is_lt {
                    doc.line_types
                        .iter()
                        .find(|lt| lt.name == value)
                        .map(|lt| lt.handle)
                        .unwrap_or(codec::types::Handle::NULL)
                } else {
                    doc.block_records
                        .iter()
                        .find(|b| b.name == value)
                        .map(|b| b.handle)
                        .unwrap_or(codec::types::Handle::NULL)
                };
                // Staged: persists on Apply.
                if let Some(ds) = self.tabs[i].scene.document.dim_styles.get_mut(&name) {
                    match field {
                        "dimblk" => ds.dimblk = handle,
                        "dimblk1" => ds.dimblk1 = handle,
                        "dimblk2" => ds.dimblk2 = handle,
                        "dimldrblk" => ds.dimldrblk = handle,
                        "dimltex_handle" => ds.dimltex_handle = handle,
                        "dimltex1_handle" => ds.dimltex1_handle = handle,
                        "dimltex2_handle" => ds.dimltex2_handle = handle,
                        _ => {}
                    }
                }
                Task::none()
    }
}

/// Read a typed style number the way command input reads one: finite and bounded,
/// with the decimal comma accepted (`parse_typed_length`). A value that does not
/// read gives `None`; the caller keeps the stored value and says so.
fn read_style_number(text: &str) -> Option<f64> {
    crate::entities::common::parse_typed_length(text)
}

/// Read a typed multileader or table style number. Text that does not read, or a
/// non-finite value, gives `None` and a message; the caller keeps the stored value.
fn read_style_f64(label: &str, text: &str, problems: &mut Vec<String>) -> Option<f64> {
    match read_style_number(text) {
        Some(v) => Some(v),
        None => {
            problems.push(format!(
                "{label} must be a number; kept the previous value."
            ));
            None
        }
    }
}

/// Read a typed whole-number multileader style field (see `read_style_f64`).
fn read_style_whole<T: std::str::FromStr>(
    label: &str,
    text: &str,
    problems: &mut Vec<String>,
) -> Option<T> {
    match text.trim().parse::<T>() {
        Ok(v) => Some(v),
        Err(_) => {
            problems.push(format!("{label} must be a whole number; kept the previous value."));
            None
        }
    }
}

/// Read a text style field: it must be a finite number inside `range`. The
/// `Err` is the message the dialog shows; the caller keeps the old value.
fn checked_style_number(
    label: &str,
    text: &str,
    range: std::ops::RangeInclusive<f64>,
) -> Result<f64, String> {
    match read_style_number(text) {
        Some(value) if range.contains(&value) => Ok(value),
        Some(_) => Err(format!(
            "{label} must be between {} and {}; kept the previous value.",
            range.start(),
            range.end()
        )),
        None => Err(format!(
            "{label} must be a number; kept the previous value."
        )),
    }
}

#[cfg(test)]
mod ds_set_handle_tests {
    // #41: picking the first arrowhead must not touch the second.
    use crate::app::OpenCADStudio;

    fn app_with_arrow_blocks() -> OpenCADStudio {
        let mut app = OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        let i = app.active_tab;
        for name in ["ARROW_A", "ARROW_B"] {
            let mut br = codec::tables::BlockRecord::new(name);
            br.handle = app.tabs[i].scene.document.allocate_handle();
            app.tabs[i]
                .scene
                .document
                .block_records
                .add(br)
                .unwrap();
        }
        let first = app.tabs[i]
            .scene
            .document
            .dim_styles
            .iter()
            .next()
            .map(|s| s.name.clone())
            .expect("fresh doc ships a dimstyle");
        app.dimstyle_selected = first;
        app
    }

    #[test]
    fn dimblk1_pick_leaves_dimblk2_alone() {
        let mut app = app_with_arrow_blocks();
        let i = app.active_tab;
        let name = app.dimstyle_selected.clone();
        let hb = app.tabs[i]
            .scene
            .document
            .block_records
            .iter()
            .find(|b| b.name == "ARROW_B")
            .map(|b| b.handle)
            .unwrap();
        app.tabs[i]
            .scene
            .document
            .dim_styles
            .get_mut(&name)
            .unwrap()
            .dimblk2 = hb;
        let _ = app.on_ds_set_handle("dimblk1", "ARROW_A".to_string());
        let ds = app.tabs[i].scene.document.dim_styles.get(&name).unwrap();
        let ha = app.tabs[i]
            .scene
            .document
            .block_records
            .iter()
            .find(|b| b.name == "ARROW_A")
            .map(|b| b.handle)
            .unwrap();
        assert_eq!(ds.dimblk1, ha, "first arrowhead takes the pick");
        assert_eq!(
            ds.dimblk2, hb,
            "picking the first arrowhead must not touch the second"
        );
    }
}

#[cfg(test)]
mod linetype_load_tests {
    // V1-020 and V1-010: LINETYPE LOAD through its message.
    use crate::app::{Message, OpenCADStudio};

    fn fresh_app() -> OpenCADStudio {
        let mut app = OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        app
    }

    #[test]
    fn a_linetype_load_that_adds_nothing_leaves_no_undo_step() {
        let mut app = fresh_app();
        let i = app.active_tab;
        let source = "*PLAIN,Plain\nA,.5,-.25\n".to_string();

        let _ = app.update(Message::LinetypeLoaded(Some(source.clone())));
        let after_first = app.tabs[i].history.undo_stack.len();
        let _ = app.update(Message::LinetypeLoaded(Some(source)));

        assert_eq!(
            app.tabs[i].history.undo_stack.len(),
            after_first,
            "the second load changes nothing, so it records no undo step"
        );
    }

    #[test]
    fn a_custom_shape_that_cannot_be_stored_is_reported_at_the_command_line() {
        let mut app = fresh_app();
        let i = app.active_tab;
        let source = "*GATE,Gate\nA,.5,[GATE,gate.shx,S=1],-.25\n".to_string();

        let _ = app.update(Message::LinetypeLoaded(Some(source)));

        assert!(
            app.command_line
                .last_error
                .as_deref()
                .is_some_and(|message| message.contains("GATE")),
            "the dropped shape is named at the command line"
        );
        assert!(app.tabs[i].scene.document.line_types.contains("GATE"));
    }
}

#[cfg(test)]
mod text_style_value_tests {
    // V1-017: a text style field that does not read, or is out of range,
    // keeps its previous value and the dialog says so.
    use crate::app::OpenCADStudio;

    #[test]
    fn a_nan_width_factor_keeps_the_width_and_is_reported() {
        let mut app = OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        let i = app.active_tab;
        let name = app.tabs[i]
            .scene
            .document
            .text_styles
            .iter()
            .next()
            .map(|s| s.name.clone())
            .expect("a fresh drawing has a text style");
        let before = app.tabs[i]
            .scene
            .document
            .text_styles
            .get(&name)
            .expect("the style exists")
            .width_factor;

        app.textstyle_selected = name.clone();
        app.textstyle_width = "NaN".to_string();
        let _ = app.on_text_style_apply();

        let after = app.tabs[i]
            .scene
            .document
            .text_styles
            .get(&name)
            .expect("the style exists")
            .width_factor;
        assert_eq!(after, before, "the width factor keeps its value");
        assert!(
            app.command_line
                .last_error
                .as_deref()
                .is_some_and(|message| message.starts_with("Width factor")),
            "the rejected width is reported: {:?}",
            app.command_line.last_error
        );
    }

    #[test]
    fn an_oblique_angle_outside_the_range_keeps_the_angle() {
        let mut app = OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        let i = app.active_tab;
        let name = app.tabs[i]
            .scene
            .document
            .text_styles
            .iter()
            .next()
            .map(|s| s.name.clone())
            .expect("a fresh drawing has a text style");
        let before = app.tabs[i]
            .scene
            .document
            .text_styles
            .get(&name)
            .expect("the style exists")
            .oblique_angle;

        app.textstyle_selected = name.clone();
        app.textstyle_oblique = "1000".to_string();
        let _ = app.on_text_style_apply();

        assert_eq!(
            app.tabs[i]
                .scene
                .document
                .text_styles
                .get(&name)
                .expect("the style exists")
                .oblique_angle,
            before,
            "an oblique angle of 1000 degrees is refused"
        );
    }
}

#[cfg(test)]
mod ui1_style_number_tests {
    // UI1-005 / UI1-006: a dimension or multileader style number that is not
    // finite, or does not read, keeps the stored value and is named.
    use crate::app::{Message, OpenCADStudio};

    #[test]
    fn a_non_finite_dimension_text_height_is_refused_and_named() {
        let mut app = OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        let i = app.active_tab;
        app.load_dimstyle_bufs(i);
        let name = app.dimstyle_selected.clone();
        let before = app.tabs[i].scene.document.dim_styles.get(&name).expect("the style exists").dimtxt;
        for text in ["inf", "NaN"] {
            app.ds_dimtxt = text.to_string();
            let _ = app.update(Message::DimStyleDialogApply);
            let after = app.tabs[i].scene.document.dim_styles.get(&name).expect("the style exists").dimtxt;
            assert_eq!(after, before, "DIMTXT {text} must not be stored");
            assert!(after.is_finite());
            assert!(
                app.command_line
                    .last_error
                    .as_deref()
                    .is_some_and(|message| message.starts_with("DIMTXT")),
                "DIMTXT {text} is reported: {:?}",
                app.command_line.last_error
            );
        }
    }

    #[test]
    fn a_non_finite_dimension_jog_angle_is_refused_and_named() {
        let mut app = OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        let i = app.active_tab;
        app.load_dimstyle_bufs(i);
        let name = app.dimstyle_selected.clone();
        let before = app.tabs[i].scene.document.dim_styles.get(&name).expect("the style exists").dimjogang;
        app.ds_dimjogang = "inf".to_string();
        let _ = app.update(Message::DimStyleDialogApply);
        let after = app.tabs[i].scene.document.dim_styles.get(&name).expect("the style exists").dimjogang;
        assert_eq!(after, before);
        assert!(
            app.command_line
                .last_error
                .as_deref()
                .is_some_and(|message| message.starts_with("DIMJOGANG")),
            "the jog angle is reported: {:?}",
            app.command_line.last_error
        );
    }

    #[test]
    fn a_non_finite_multileader_landing_distance_is_refused_and_named() {
        let mut app = OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        let _ = app.update(Message::MLeaderStyleDialogOpen);
        let i = app.active_tab;
        let before = app
            .mleaderstyle_mut(i)
            .expect("the selected multileader style exists")
            .landing_distance;
        app.mls_landing_distance = "inf".to_string();
        let _ = app.update(Message::MLeaderStyleApply);
        let after = app
            .mleaderstyle_mut(i)
            .expect("the selected multileader style exists")
            .landing_distance;
        assert_eq!(after, before);
        assert!(
            app.command_line
                .last_error
                .as_deref()
                .is_some_and(|message| message.starts_with("Landing distance")),
            "the landing distance is reported: {:?}",
            app.command_line.last_error
        );
    }

    #[test]
    fn a_multileader_block_scale_that_does_not_read_is_named() {
        let mut app = OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        let _ = app.update(Message::MLeaderStyleDialogOpen);
        let i = app.active_tab;
        let before = app
            .mleaderstyle_mut(i)
            .expect("the selected multileader style exists")
            .block_content_scale_x;
        app.mls_block_scale_x = "abc".to_string();
        let _ = app.update(Message::MLeaderStyleApply);
        let after = app
            .mleaderstyle_mut(i)
            .expect("the selected multileader style exists")
            .block_content_scale_x;
        assert_eq!(after, before);
        assert!(
            app.command_line
                .history_plain_text()
                .contains("Block scale X must be a number"),
            "the block scale is named in the command line"
        );
    }
}

#[cfg(test)]
mod dimstyle_range_tests {
    use crate::app::test_outcome::{refused, succeeds};
    // V1-017: a dimension value outside the range AutoCAD enforces (CD1-025), or
    // one that does not read, is refused by name with its range; the stored value
    // stays as it was.
    use crate::app::OpenCADStudio;

    /// The dialog's buffers loaded from the drawing's "Standard" dimension style,
    /// with the stored values read back before any edit.
    fn loaded(app: &mut OpenCADStudio) -> (usize, codec::tables::DimStyle) {
        app.automation_op(r#"{"op":"new"}"#);
        let i = app.active_tab;
        app.dimstyle_selected = "Standard".to_string();
        app.load_dimstyle_bufs(i);
        let style = app.tabs[i]
            .scene
            .document
            .dim_styles
            .get("Standard")
            .expect("a fresh drawing has the Standard dimension style")
            .clone();
        (i, style)
    }

    #[test]
    fn an_out_of_range_whole_number_is_refused_by_name_and_range() {
        let mut app = OpenCADStudio::new_for_test();
        let (i, before) = loaded(&mut app);
        app.ds_dimdec = "9".to_string();
        app.apply_dimstyle_bufs(i);
        let after = app.tabs[i]
            .scene
            .document
            .dim_styles
            .get("Standard")
            .expect("the style exists");
        assert_eq!(after.dimdec, before.dimdec, "DIMDEC keeps its value");
        let history = app.command_line.history_plain_text();
        assert!(
            history.contains("DIMDEC must be from 0 to 8"),
            "the range is named: {history}"
        );
    }

    #[test]
    fn a_zero_length_factor_and_a_non_positive_text_height_are_refused() {
        let mut app = OpenCADStudio::new_for_test();
        let (i, before) = loaded(&mut app);
        app.ds_dimlfac = "0".to_string();
        app.ds_dimtxt = "-2".to_string();
        app.apply_dimstyle_bufs(i);
        let after = app.tabs[i]
            .scene
            .document
            .dim_styles
            .get("Standard")
            .expect("the style exists");
        assert_eq!(after.dimlfac, before.dimlfac, "DIMLFAC keeps its value");
        assert_eq!(after.dimtxt, before.dimtxt, "DIMTXT keeps its value");
        let history = app.command_line.history_plain_text();
        assert!(
            history.contains("DIMLFAC must be a number other than zero"),
            "{history}"
        );
        assert!(
            history.contains("DIMTXT must be a number above zero"),
            "{history}"
        );
    }

    #[test]
    fn a_comma_decimal_is_read_and_a_non_finite_value_is_refused_by_name() {
        // A dialog number reads like command input: the comma is the decimal point.
        let mut app = OpenCADStudio::new_for_test();
        let (i, before) = loaded(&mut app);
        app.ds_dimasz = "2,5".to_string();
        let _ = app.update(crate::app::Message::DimStyleDialogApply);
        let after = app.tabs[i]
            .scene
            .document
            .dim_styles
            .get("Standard")
            .expect("the style exists");
        assert_eq!(after.dimasz, 2.5, "DIMASZ 2,5 is stored as 2.5");
        assert_ne!(after.dimasz, before.dimasz);

        app.ds_dimasz = "inf".to_string();
        let _ = app.update(crate::app::Message::DimStyleDialogApply);
        let after = app.tabs[i]
            .scene
            .document
            .dim_styles
            .get("Standard")
            .expect("the style exists");
        assert_eq!(after.dimasz, 2.5, "DIMASZ inf keeps the stored 2.5");
        assert!(
            app.command_line
                .history_plain_text()
                .contains("DIMASZ must be a number"),
            "the unreadable value is named"
        );
    }

    /// V1-017: three dimension variables with three different ranges, checked through
    /// Apply. DIMDEC is a whole number from 0 to 8, DIMLFAC any number but zero, and
    /// DIMTXT a number above zero (the SETVAR table, CD1-025).
    #[test]
    fn three_dimension_variables_with_different_ranges_are_checked_through_apply() {
        let mut app = OpenCADStudio::new_for_test();
        let (i, before) = loaded(&mut app);
        app.ds_dimdec = "9".to_string();
        app.ds_dimlfac = "0".to_string();
        app.ds_dimtxt = "-2".to_string();
        let _ = app.update(crate::app::Message::DimStyleDialogApply);
        let after = app.tabs[i]
            .scene
            .document
            .dim_styles
            .get("Standard")
            .expect("the style exists");
        assert_eq!(after.dimdec, before.dimdec, "DIMDEC keeps its value");
        assert_eq!(after.dimlfac, before.dimlfac, "DIMLFAC keeps its value");
        assert_eq!(after.dimtxt, before.dimtxt, "DIMTXT keeps its value");
        let history = app.command_line.history_plain_text();
        assert!(history.contains("DIMDEC must be from 0 to 8"), "{history}");
        assert!(
            history.contains("DIMLFAC must be a number other than zero"),
            "{history}"
        );
        assert!(
            history.contains("DIMTXT must be a number above zero"),
            "{history}"
        );
    }

    #[test]
    fn values_inside_the_three_ranges_are_stored_through_apply() {
        let mut app = OpenCADStudio::new_for_test();
        let (i, _) = loaded(&mut app);
        app.ds_dimdec = "4".to_string();
        app.ds_dimlfac = "-2".to_string();
        app.ds_dimtxt = "2,5".to_string();
        let _ = app.update(crate::app::Message::DimStyleDialogApply);
        let after = app.tabs[i]
            .scene
            .document
            .dim_styles
            .get("Standard")
            .expect("the style exists");
        assert_eq!(after.dimdec, 4);
        assert_eq!(
            after.dimlfac, -2.0,
            "a negative factor other than zero is in range"
        );
        assert_eq!(after.dimtxt, 2.5);
    }

    #[test]
    fn an_in_range_value_is_stored() {
        let mut app = OpenCADStudio::new_for_test();
        let (i, _) = loaded(&mut app);
        app.ds_dimdec = "4".to_string();
        app.ds_dimtxt = "2.5".to_string();
        app.apply_dimstyle_bufs(i);
        let after = app.tabs[i]
            .scene
            .document
            .dim_styles
            .get("Standard")
            .expect("the style exists");
        assert_eq!(after.dimdec, 4);
        assert_eq!(after.dimtxt, 2.5);
    }

    #[test]
    fn whole_number_variables_with_autocad_2027_ranges_are_refused_through_apply() {
        // DIMLUNIT takes 1 to 6, DIMLWD takes -3 to 211, and DIMDSEP names no range:
        // a value it cannot take is refused with AutoCAD's text (measured 2027).
        let mut app = OpenCADStudio::new_for_test();
        let (i, before) = loaded(&mut app);
        app.ds_dimlunit = "9999".to_string();
        app.ds_dimlwd = "9999".to_string();
        app.ds_dimdsep = "-1".to_string();
        let _ = app.update(crate::app::Message::DimStyleDialogApply);
        let after = app.tabs[i]
            .scene
            .document
            .dim_styles
            .get("Standard")
            .expect("the style exists");
        assert_eq!(after.dimlunit, before.dimlunit, "DIMLUNIT keeps its value");
        assert_eq!(after.dimlwd, before.dimlwd, "DIMLWD keeps its value");
        assert_eq!(after.dimdsep, before.dimdsep, "DIMDSEP keeps its value");
        let history = app.command_line.history_plain_text();
        assert!(
            history.contains("DIMLUNIT must be from 1 to 6"),
            "{history}"
        );
        assert!(
            history.contains("DIMLWD must be from -3 to 211"),
            "{history}"
        );
        assert!(
            history.contains("Cannot set DIMDSEP to that value."),
            "{history}"
        );
    }

    #[test]
    fn whole_number_variables_with_autocad_2027_ranges_are_checked_through_setvar() {
        // SETVAR reads the same table as the dialog: DIMLWD takes -1 (ByLayer) and 211,
        // DIMZIN takes 0 to 15, and DIMDSEP refuses a code outside its range by name.
        let mut app = OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        let i = app.active_tab;
        let style_name = app.tabs[i]
            .scene
            .document
            .header
            .current_dimstyle_name
            .clone();
        let stored = |app: &OpenCADStudio| {
            app.tabs[i]
                .scene
                .document
                .dim_styles
                .get(&style_name)
                .expect("the current style exists")
                .clone()
        };
        succeeds(&mut app, |a| a.run_command_line("SETVAR DIMLWD -1"));
        assert_eq!(stored(&app).dimlwd, -1, "-1 (ByLayer) is accepted");
        succeeds(&mut app, |a| a.run_command_line("SETVAR DIMLWD 211"));
        assert_eq!(stored(&app).dimlwd, 211, "211 is the largest in range");
        let zin_before = stored(&app).dimzin;
        refused(&mut app, "SETVAR: integer from 0 to 15 required.", |a| {
            a.run_command_line("SETVAR DIMZIN 16")
        });
        assert_eq!(stored(&app).dimzin, zin_before, "DIMZIN 16 keeps its value");
        let history = app.command_line.history_plain_text();
        assert!(
            history.contains("SETVAR: integer from 0 to 15 required."),
            "{history}"
        );
    }

    #[test]
    fn setvar_dimdsep_takes_one_character_and_refuses_longer_text() {
        // DIMDSEP takes a typed character (measured, AutoCAD 2027): one character is
        // stored as its code; longer text is refused with AutoCAD's text and keeps the value.
        let mut app = OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        let i = app.active_tab;
        let style_name = app.tabs[i]
            .scene
            .document
            .header
            .current_dimstyle_name
            .clone();
        let stored = |app: &OpenCADStudio| {
            app.tabs[i]
                .scene
                .document
                .dim_styles
                .get(&style_name)
                .expect("the current style exists")
                .clone()
        };
        succeeds(&mut app, |a| a.run_command_line("SETVAR DIMDSEP ,"));
        assert_eq!(stored(&app).dimdsep, i16::from(b','), "a comma is stored");
        succeeds(&mut app, |a| a.run_command_line("SETVAR DIMDSEP 5"));
        assert_eq!(
            stored(&app).dimdsep,
            i16::from(b'5'),
            "the character 5 is stored"
        );
        refused(&mut app, "Cannot set DIMDSEP to that value.", |a| {
            a.run_command_line("SETVAR DIMDSEP ab")
        });
        assert_eq!(stored(&app).dimdsep, i16::from(b'5'), "ab keeps the value");
        let history = app.command_line.history_plain_text();
        assert!(
            history.contains("Cannot set DIMDSEP to that value."),
            "{history}"
        );
    }

    #[test]
    fn the_dialog_dimdsep_field_takes_one_character_and_refuses_longer_text() {
        let mut app = OpenCADStudio::new_for_test();
        let (i, before) = loaded(&mut app);
        app.ds_dimdsep = "ab".to_string();
        app.apply_dimstyle_bufs(i);
        let after = app.tabs[i]
            .scene
            .document
            .dim_styles
            .get("Standard")
            .expect("the style exists");
        assert_eq!(after.dimdsep, before.dimdsep, "ab keeps the value");
        let history = app.command_line.history_plain_text();
        assert!(
            history.contains("Cannot set DIMDSEP to that value."),
            "{history}"
        );
        app.ds_dimdsep = ",".to_string();
        app.apply_dimstyle_bufs(i);
        let after = app.tabs[i]
            .scene
            .document
            .dim_styles
            .get("Standard")
            .expect("the style exists");
        assert_eq!(after.dimdsep, i16::from(b','), "a comma is stored");
        app.ds_dimdsep = String::new();
        app.apply_dimstyle_bufs(i);
        let after = app.tabs[i]
            .scene
            .document
            .dim_styles
            .get("Standard")
            .expect("the style exists");
        assert_eq!(
            after.dimdsep,
            i16::from(b','),
            "a blank field is refused and keeps the value"
        );
    }
}

#[cfg(test)]
mod table_style_number_tests {
    // UI1-006: a table style number that does not read keeps its stored value and is
    // named on the command line when Apply runs.
    use crate::app::{Message, OpenCADStudio};

    /// Open the table style dialog and read the data row's text height it shows.
    fn opened(app: &mut OpenCADStudio) -> (usize, f64) {
        app.automation_op(r#"{"op":"new"}"#);
        let _ = app.update(Message::TableStyleDialogOpen);
        let i = app.active_tab;
        let height = app
            .tablestyle_mut(i)
            .expect("the table style the dialog opens on exists")
            .data_row_style
            .text_height;
        (i, height)
    }

    #[test]
    fn a_table_cell_height_that_does_not_read_keeps_its_value_and_is_named() {
        let mut app = OpenCADStudio::new_for_test();
        let (i, before) = opened(&mut app);
        let _ = app.update(Message::TableStyleCellEdit {
            row: 0,
            field: "height",
            value: "abc".to_string(),
        });
        let _ = app.update(Message::TableStyleApply);
        let after = app
            .tablestyle_mut(i)
            .expect("the table style exists")
            .data_row_style
            .text_height;
        assert_eq!(after, before, "the data row height keeps its value");
        assert!(
            app.command_line
                .history_plain_text()
                .contains("Data row text height must be a number"),
            "the field is named: {}",
            app.command_line.history_plain_text()
        );
    }

    #[test]
    fn a_table_cell_height_with_a_decimal_comma_is_stored() {
        let mut app = OpenCADStudio::new_for_test();
        let (i, _) = opened(&mut app);
        let _ = app.update(Message::TableStyleCellEdit {
            row: 0,
            field: "height",
            value: "2,5".to_string(),
        });
        let _ = app.update(Message::TableStyleApply);
        let after = app
            .tablestyle_mut(i)
            .expect("the table style exists")
            .data_row_style
            .text_height;
        assert_eq!(after, 2.5);
    }

    #[test]
    fn a_table_margin_that_does_not_read_keeps_its_value_and_is_named() {
        let mut app = OpenCADStudio::new_for_test();
        let (i, _) = opened(&mut app);
        let (horizontal_before, vertical_before) = {
            let style = app.tablestyle_mut(i).expect("the table style exists");
            (style.horizontal_margin, style.vertical_margin)
        };
        let _ = app.update(Message::TableStyleEdit {
            field: "hmargin",
            value: "abc".to_string(),
        });
        let _ = app.update(Message::TableStyleEdit {
            field: "vmargin",
            value: "inf".to_string(),
        });
        let _ = app.update(Message::TableStyleApply);
        let style = app.tablestyle_mut(i).expect("the table style exists");
        assert_eq!(
            style.horizontal_margin, horizontal_before,
            "the horizontal margin keeps its value"
        );
        assert_eq!(
            style.vertical_margin, vertical_before,
            "the vertical margin keeps its value"
        );
        let history = app.command_line.history_plain_text();
        assert!(
            history.contains("Horizontal margin must be a number"),
            "{history}"
        );
        assert!(
            history.contains("Vertical margin must be a number"),
            "{history}"
        );
    }

    #[test]
    fn a_table_border_line_weight_that_is_not_a_whole_number_is_named() {
        let mut app = OpenCADStudio::new_for_test();
        let (i, _) = opened(&mut app);
        let before = app
            .tablestyle_mut(i)
            .expect("the table style exists")
            .data_row_style
            .left_border
            .line_weight
            .value();
        let _ = app.update(Message::TableStyleBorderEdit {
            cell: 0,
            border: 0,
            field: "lw",
            value: "heavy".to_string(),
        });
        let _ = app.update(Message::TableStyleApply);
        let after = app
            .tablestyle_mut(i)
            .expect("the table style exists")
            .data_row_style
            .left_border
            .line_weight
            .value();
        assert_eq!(after, before, "the left border keeps its line weight");
        assert!(
            app.command_line
                .history_plain_text()
                .contains("Data row left border line weight must be a whole number"),
            "the field is named: {}",
            app.command_line.history_plain_text()
        );
    }
}
