use crate::lexer::Span;

pub type NodeId = u64;

#[derive(Debug, Clone, PartialEq)]
pub struct Spanned<T> {
    pub id: NodeId,
    pub span: Span,
    pub node: T,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MixScript {
    pub items: Vec<Spanned<TopItem>>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum TopItem {
    Set(Vec<Assign>),
    Track(TrackDecl),
    Preset(PresetDecl),
    Template(TemplateDecl),
    Timeline(Vec<Spanned<TimelineStmt>>),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Assign {
    pub key: String,
    pub value: Spanned<Expr>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TrackDecl {
    pub id: String,
    pub path: String,
    pub props: Vec<Assign>,
    /// The `{ ... }` block, if the declaration has one.
    pub block: Option<Span>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PresetDecl {
    pub name: String,
    pub kind: String,
    pub props: Vec<Assign>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TemplateParam {
    pub name: String,
    pub default: Option<Spanned<Expr>>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TemplateDecl {
    pub name: String,
    pub params: Vec<TemplateParam>,
    pub body: Vec<Spanned<TimelineStmt>>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum TimelineStmt {
    Play(PlayStmt),
    At(AtBlock),
    Ramp(RampStmt),
    SetParam(SetParamStmt),
    UsePreset(UsePresetStmt),
    ApplyTemplate(ApplyTemplateStmt),
}

#[derive(Debug, Clone, PartialEq)]
pub struct PlayStmt {
    pub track_id: String,
    pub deck: String,
    pub deck_span: Span,
    pub at: Spanned<TimeExpr>,
    pub props: Vec<Assign>,
    /// The song's own effects: automation that belongs to this song, follows it when it moves,
    /// and is timed on the song's beat grid (`Nb` / `bar X.Y` count from the track's first
    /// downbeat, the same scale as `cue_in`). Targets name no deck (`eq.low`): the song's deck.
    pub effects: Vec<Spanned<TimelineStmt>>,
    /// The `{ ... }` block, if the statement has one.
    pub block: Option<Span>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct AtBlock {
    pub at: Spanned<TimeExpr>,
    pub body: Vec<Spanned<TimelineStmt>>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RampLeg {
    pub to_val: Spanned<Expr>,
    pub to_at: Spanned<TimeExpr>,
    pub curve: Option<Spanned<String>>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RampStmt {
    pub target: TargetExpr,
    pub from_val: Spanned<Expr>,
    pub from_at: Spanned<TimeExpr>,
    pub legs: Vec<RampLeg>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SetParamStmt {
    pub target: TargetExpr,
    pub value: Spanned<Expr>,
    pub at: Option<Spanned<TimeExpr>>,
    /// `true` for standalone `point target = val at time` statements (unconnected).
    pub isolated: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct UsePresetStmt {
    pub preset_name: String,
    /// `on deck X`; omitted inside a song, where the song's deck is used.
    pub deck: Option<String>,
    pub at: Option<Spanned<TimeExpr>>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ApplyTemplateStmt {
    pub template_name: String,
    pub args: Vec<TemplateArg>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TemplateArg {
    pub name: String,
    pub value: Spanned<Expr>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub enum TargetExpr {
    Tempo,
    Crossfader,
    DeckField {
        deck: ExprOrIdent,
        path: Vec<String>,
    },
    BusField {
        bus: ExprOrIdent,
        path: Vec<String>,
    },
    /// A deck parameter without a deck (`eq.low`): inside a song, the song's deck.
    SongField {
        path: Vec<String>,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub enum ExprOrIdent {
    Ident(String),
}

#[derive(Debug, Clone, PartialEq)]
pub enum TimeExpr {
    /// `bar 32` or `bar 32.1`
    BarBeat(f64, f64),
    /// Relative beats (`+16b` or `-2b` or `+bars*0.5b`)
    RelativeBeats(Spanned<Expr>),
    /// Absolute beats (`64b`)
    AbsoluteBeats(Spanned<Expr>),
    /// Wall-clock seconds (`03:10.000s` or `12.5s`)
    Seconds(f64),
}

#[derive(Debug, Clone, PartialEq)]
pub enum Unit {
    None,
    Percent,
    Db,
    Hz,
    Khz,
    Beats,
    Seconds,
}

#[derive(Debug, Clone, PartialEq)]
pub enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Expr {
    Number(f64, Unit),
    Ident(String),
    StringLit(String),
    Neg(Box<Spanned<Expr>>),
    Binary(Box<Spanned<Expr>>, BinOp, Box<Spanned<Expr>>),
}
