use codec::{EntityType, Handle};
use glam::DVec3;
use crate::command::{CadCommand, CmdOption, CmdResult};

#[derive(Clone, Copy)]
pub struct Settings {
    pub tolerance: f64,
    pub ignore: u16,
    pub optimize: bool,
    pub overlap: bool,
    pub end_to_end: bool,
    pub associativity: bool,
}
impl Default for Settings {
    fn default() -> Self { Self { tolerance: 1e-6, ignore: 0, optimize: true,
        overlap: true, end_to_end: true, associativity: true } }
}
fn remembered() -> &'static std::sync::Mutex<Settings> {
    static SETTINGS: std::sync::OnceLock<std::sync::Mutex<Settings>> = std::sync::OnceLock::new();
    SETTINGS.get_or_init(|| std::sync::Mutex::new(Settings::default()))
}
enum Step { Selection, Options, Ignore, Tolerance, Optimize, Overlap, EndToEnd, Associativity }
pub struct OverkillCommand { selected: Vec<Handle>, step: Step, settings: Settings }
impl OverkillCommand {
    pub fn new(selected: Vec<Handle>) -> Self {
        let step = if selected.is_empty() { Step::Selection } else { Step::Options };
        Self { selected, step, settings: *remembered().lock().unwrap_or_else(|e|e.into_inner()) }
    }
    fn finish(&self) -> CmdResult {
        let s = self.settings;
        *remembered().lock().unwrap_or_else(|e|e.into_inner())=s;
        CmdResult::Relaunch(format!("OVERKILL_APPLY {} {} {} {} {} {}", s.tolerance,
            s.ignore, u8::from(s.optimize), u8::from(s.overlap), u8::from(s.end_to_end),
            u8::from(s.associativity)), self.selected.clone())
    }
}
impl CadCommand for OverkillCommand {
    fn name(&self) -> &'static str { "OVERKILL" }
    fn prompt(&self) -> String {
        match self.step {
            Step::Selection => "Select objects:".into(),
            Step::Options => format!("Tolerance={}  Ignore={}  Optimize={}  Overlap={}  End-to-end={}\nEnter an option [Done/Ignore/tOlerance/optimize Plines/combine parTial overlap/combine Endtoend/Associativity] <Done>:", self.settings.tolerance, self.settings.ignore, self.settings.optimize, self.settings.overlap, self.settings.end_to_end),
            Step::Ignore => "Properties to ignore [None/All/Color/LAyer/Ltype/ltScale/LWeight/Thickness/TRansparency/plotSTyle/Material]:".into(),
            Step::Tolerance => format!("Specify tolerance <{}>:", self.settings.tolerance),
            Step::Optimize => format!("Optimize segments within polylines [Yes/No] <{}>:",if self.settings.optimize{"Yes"}else{"No"}),
            Step::Overlap => format!("Combine partially overlapping objects [Yes/No] <{}>:",if self.settings.overlap{"Yes"}else{"No"}),
            Step::EndToEnd => format!("Combine end-to-end objects [Yes/No] <{}>:",if self.settings.end_to_end{"Yes"}else{"No"}),
            Step::Associativity => format!("Maintain associative objects [Yes/No] <{}>:",if self.settings.associativity{"Yes"}else{"No"}),
        }
    }
    fn options(&self) -> Vec<CmdOption> {
        match self.step {
            Step::Options => [("Done","D"),("Ignore","I"),("Tolerance","O"),("Optimize polylines","P"),("Combine overlap","T"),("Combine end-to-end","E"),("Associativity","A")].into_iter().map(|(l,k)|CmdOption::new(l,k)).collect(),
            Step::Optimize|Step::Overlap|Step::EndToEnd|Step::Associativity => vec![CmdOption::new("Yes","Y"),CmdOption::new("No","N")],
            _ => Vec::new(),
        }
    }
    fn is_selection_gathering(&self) -> bool { matches!(self.step,Step::Selection) }
    fn on_selection_complete(&mut self, handles: Vec<Handle>) -> CmdResult { self.selected=handles; CmdResult::NeedPoint }
    fn wants_text_input(&self) -> bool { !self.is_selection_gathering() }
    fn on_point(&mut self, _:DVec3) -> CmdResult { CmdResult::NeedPoint }
    fn on_enter(&mut self) -> CmdResult {
        match self.step {
            Step::Selection if self.selected.is_empty() => CmdResult::Cancel,
            Step::Options => self.finish(),
            _ => { self.step=Step::Options; CmdResult::NeedPoint }
        }
    }
    fn on_text_input(&mut self, text:&str) -> Option<CmdResult> {
        let k=text.trim().to_ascii_uppercase();
        match self.step {
            Step::Options => match k.as_str() {
                "D"|"DONE" => return Some(self.finish()),
                "I"|"IGNORE" => self.step=Step::Ignore,
                "O"|"TOLERANCE" => self.step=Step::Tolerance,
                "P"|"PLINES" => self.step=Step::Optimize,
                "T"|"PARTIAL" => self.step=Step::Overlap,
                "E"|"ENDTOEND" => self.step=Step::EndToEnd,
                "A"|"ASSOCIATIVITY" => self.step=Step::Associativity,
                _=>return Some(CmdResult::ReportError(crate::tf!("OVERKILL: \"{}\" is not an option. Use D, I, O, P, T, E or A.", text.trim()).into_owned())),
            },
            Step::Ignore => {
                let flag=match k.as_str() { "N"|"NONE"=>{self.settings.ignore=0;0}, "A"|"ALL"=>511,
                    "C"|"COLOR"=>1,"LA"|"LAYER"=>2,"L"|"LTYPE"=>4,"S"|"LTSCALE"=>8,
                    "LW"|"LWEIGHT"=>16,"T"|"THICKNESS"=>32,"TR"|"TRANSPARENCY"=>64,
                    "ST"|"PLOTSTYLE"=>128,"M"|"MATERIAL"=>256,_=>return Some(CmdResult::ReportError(crate::tf!("OVERKILL: \"{}\" is not an ignore setting. Use N, A, C, LA, L, S, LW, T, TR, ST or M.", text.trim()).into_owned()))};
                self.settings.ignore|=flag; self.step=Step::Options;
            }
            Step::Tolerance => {
                let raw = text.trim();
                match crate::entities::common::parse_typed_length(raw) {
                    Some(v) if v >= 0.0 => {
                        self.settings.tolerance=v; self.step=Step::Options;
                    }
                    _ => return Some(CmdResult::ReportError(
                        crate::tf!(
                            "OVERKILL: tolerance must be a length of zero or more (got \"{raw}\").",
                            raw = raw
                        )
                        .into_owned(),
                    )),
                }
            }
            Step::Optimize|Step::Overlap|Step::EndToEnd|Step::Associativity => {
                let yes=match k.as_str(){"Y"|"YES"=>true,"N"|"NO"=>false,_=>return Some(CmdResult::ReportError(crate::t!("OVERKILL: answer Y or N.").into_owned()))};
                match self.step {Step::Optimize=>self.settings.optimize=yes,Step::Overlap=>self.settings.overlap=yes,
                    Step::EndToEnd=>self.settings.end_to_end=yes,Step::Associativity=>self.settings.associativity=yes,_=>{}}
                self.step=Step::Options;
            }
            _=>{},
        }
        Some(CmdResult::NeedPoint)
    }
}

#[cfg(test)]
thread_local! {
    /// Pairs of objects the OVERKILL loop compared, and normalized copies it made,
    /// on this thread. The tests read them to prove the loop's cost.
    pub(crate) static PAIR_CHECKS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    pub(crate) static NORMALIZED_COPIES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The fields every merge test needs equal: layer, linetype, thickness and, for
/// lines, the normal. A pair that differs in any of them cannot merge, so the
/// loop never compares it.
type MergeGroup = (String, String, u64, [u64; 3]);

/// Groups the normalized objects by `MergeGroup`. Returns each object's group and
/// the members of every group in ascending position order. Zero and negative
/// zero share one bit pattern, so equal values always fall in one group.
pub(crate) fn merge_groups(keys: &[EntityType]) -> (Vec<usize>, Vec<Vec<usize>>) {
    let bits = |value: f64| (value + 0.0).to_bits();
    let mut group_of_key: std::collections::HashMap<MergeGroup, usize> = std::collections::HashMap::new();
    let mut members: Vec<Vec<usize>> = Vec::new();
    let mut group_of = Vec::with_capacity(keys.len());
    for (position, entity) in keys.iter().enumerate() {
        let common = entity.common();
        let (thickness, normal) = match entity {
            EntityType::Line(l) => (l.thickness, [l.normal.x, l.normal.y, l.normal.z]),
            EntityType::Circle(c) => (c.thickness, [0.0; 3]),
            EntityType::Arc(a) => (a.thickness, [0.0; 3]),
            EntityType::LwPolyline(p) => (p.thickness, [0.0; 3]),
            _ => (0.0, [0.0; 3]),
        };
        let key: MergeGroup = (
            common.layer.clone(),
            common.linetype.clone(),
            bits(thickness),
            normal.map(bits),
        );
        let group = *group_of_key.entry(key).or_insert_with(|| {
            members.push(Vec::new());
            members.len() - 1
        });
        members[group].push(position);
        group_of.push(group);
    }
    (group_of, members)
}

pub fn normalized(entity:&EntityType, ignore:u16) -> EntityType {
    #[cfg(test)]
    NORMALIZED_COPIES.with(|count| count.set(count.get() + 1));
    let mut e=entity.clone();
    let common=e.common_mut();
    let default=codec::entities::EntityCommon::new();
    common.handle=Handle::NULL;
    if ignore&1!=0 {common.color=default.color;common.color_name=None;common.color_book_handle=None;}
    if ignore&2!=0 {common.layer.clear();}
    if ignore&4!=0 {common.linetype.clear();common.linetype_handle=None;}
    if ignore&8!=0 {common.linetype_scale=1.0;}
    if ignore&16!=0 {common.line_weight=default.line_weight;}
    if ignore&64!=0 {common.transparency=default.transparency;}
    if ignore&128!=0 {common.plotstyle_flags=0;common.plotstyle_handle=None;}
    if ignore&256!=0 {common.material_flags=0;common.material_handle=None;}
    if ignore&32!=0 {match &mut e {EntityType::Line(v)=>v.thickness=0.0,
        EntityType::Circle(v)=>v.thickness=0.0,EntityType::Arc(v)=>v.thickness=0.0,
        EntityType::LwPolyline(v)=>v.thickness=0.0,_=>{}}}
    e
}

pub fn optimize(entity:&mut EntityType, tolerance:f64) {
    if let EntityType::LwPolyline(p)=entity {
        // Width changes and bulged spans carry geometry that must be retained.
        if p.vertices.iter().any(|v|v.bulge!=0.0||v.start_width!=0.0||v.end_width!=0.0) {return;}
        let points:Vec<_>=p.vertices.iter().map(|v|[v.location.x,v.location.y,p.elevation]).collect();
        let indices=kernel::space::simplify_linear_chain(&points,tolerance);
        if indices.len()>=if p.is_closed{3}else{2} {
            p.vertices=indices.into_iter().map(|i|p.vertices[i].clone()).collect();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use codec::entities::{Line, LwPolyline};
    use codec::types::{Color, Vector2};

    /// The tolerance is a length: feet and inches are read, and text that is
    /// not a non-negative length is refused with a message at the same prompt.
    #[test]
    fn typed_tolerance_is_a_length_and_refusals_keep_the_prompt() {
        let mut command = OverkillCommand::new(vec![Handle::new(1)]);
        assert!(matches!(command.on_text_input("O"), Some(CmdResult::NeedPoint)));
        for text in ["abc", "-1"] {
            let Some(CmdResult::ReportError(message)) = command.on_text_input(text) else {
                panic!("{text} must be refused with a message");
            };
            assert!(message.contains(text), "{text}: {message}");
            assert!(matches!(command.step, Step::Tolerance));
        }
        assert!(matches!(command.on_text_input("1'-0\""), Some(CmdResult::NeedPoint)));
        assert!((command.settings.tolerance - 12.0).abs() < 1e-12, "{}", command.settings.tolerance);
        assert!(matches!(command.step, Step::Options));
    }

    /// A keyword OVERKILL does not take is refused by name at the same prompt, at
    /// the options, ignore and yes/no steps alike, so no input is dropped (KN1-066).
    #[test]
    fn unknown_keywords_are_refused_by_name_at_the_same_prompt() {
        let mut command = OverkillCommand::new(vec![Handle::new(1)]);
        let Some(CmdResult::ReportError(message)) = command.on_text_input("Z") else {
            panic!("an unknown option is refused with a message");
        };
        assert!(message.contains("\"Z\" is not an option"), "{message}");
        assert!(matches!(command.step, Step::Options));

        command.on_text_input("I");
        assert!(matches!(
            command.on_text_input("NOPE"),
            Some(CmdResult::ReportError(message)) if message.contains("\"NOPE\" is not an ignore setting")
        ));
        assert!(matches!(command.step, Step::Ignore));

        command.on_text_input("N");
        command.on_text_input("P");
        assert!(matches!(
            command.on_text_input("MAYBE"),
            Some(CmdResult::ReportError(message)) if message.contains("answer Y or N")
        ));
        assert!(matches!(command.step, Step::Optimize));
    }

    #[test]
    fn normalization_ignores_only_the_requested_properties() {
        let mut first = Line::from_coords(0.0, 0.0, 0.0, 2.0, 0.0, 0.0);
        first.common.handle = Handle::new(1);
        first.common.layer = "FIRST".into();
        first.common.color = Color::from_index(1);
        let mut second = first.clone();
        second.common.handle = Handle::new(2);
        second.common.layer = "SECOND".into();
        second.common.color = Color::from_index(2);

        assert_ne!(normalized(&EntityType::Line(first.clone()), 0), normalized(&EntityType::Line(second.clone()), 0));
        assert_eq!(normalized(&EntityType::Line(first), 1 | 2), normalized(&EntityType::Line(second), 1 | 2));
    }

    #[test]
    fn polyline_optimization_removes_only_plain_collinear_vertices() {
        let mut plain = EntityType::LwPolyline(LwPolyline::from_points(vec![
            Vector2::new(0.0, 0.0),
            Vector2::new(1.0, 0.0),
            Vector2::new(2.0, 0.0),
        ]));
        optimize(&mut plain, 1e-9);
        let EntityType::LwPolyline(plain) = plain else { unreachable!() };
        assert_eq!(plain.vertices.len(), 2);

        let mut styled = LwPolyline::from_points(vec![
            Vector2::new(0.0, 0.0),
            Vector2::new(1.0, 0.0),
            Vector2::new(2.0, 0.0),
        ]);
        styled.vertices[1].start_width = 1.0;
        let mut styled = EntityType::LwPolyline(styled);
        optimize(&mut styled, 1e-9);
        let EntityType::LwPolyline(styled) = styled else { unreachable!() };
        assert_eq!(styled.vertices.len(), 3);
    }
}
