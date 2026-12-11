//! JSON wire codec for protocol v1 (Step 5).
//!
//! The protocol crate is serialization-free by design, so the shell
//! owns the wire format. This module mirrors the protocol types with
//! serde structs and converts between the two. The wire format is
//! JSON with snake_case field names and an envelope `"type"` field:
//!
//!   {"type":"Hello","protocol_version":1,"app_id":"<endpoint>","shell_version":"0.1.0"}
//!   {"type":"Welcome","protocol_version":1,"app_name":"Demo Tasks"}
//!   {"type":"Snapshot","version":N,"root":Node,"data":{...}?}
//!   {"type":"Patch","base_version":N,"version":M,"upserts":[Node],"deletes":[id],"moves":[...]}
//!   {"type":"DataUpdate","path":"/status","value":<any>}  (null deletes)
//!   {"type":"Event","event_id":N,"tree_version":N,"node_id":N,"kind":"Click","value":{"kind":"None"}}
//!   {"type":"ResyncRequest","have_version":N}
//!   {"type":"EventAck","event_id":N}
//!   {"type":"EventError","event_id":N,"code":"UnknownNode","message":"..."}
//!   {"type":"Ping","nonce":N} / {"type":"Pong","nonce":N}
//!
//! Every Node sub-object (layout, style, props, accessibility,
//! events, children) is optional on the wire; a missing sub-object
//! means the protocol defaults. Unknown `"type"` values, unknown
//! enum strings, and malformed JSON are errors, never panics. Input
//! larger than [`MAX_WIRE_MESSAGE_LEN`] is rejected before parsing,
//! so an app cannot make the shell allocate unbounded memory.
//!
//! JSON is the local-development encoding. A binary codec is a
//! later decision (see docs/protocol-v1.md); when it lands, only
//! this module changes.

use std::fmt;

use mugen_protocol::{
    Accessibility, AccessibilityRelationships, AccessibilityRole, AccessibilityStates, Align,
    AutoComplete, Axis, CheckedState, ClientMessage, Color, CurrentState, DataValue, Event,
    EventBinding, EventErrorCode, EventKind, EventValue, Insets, InvalidState, Justify, Layout,
    LayoutKind, Length, LivePoliteness, LiveRegion, LiveRelevant, Node, NodeKind, NodeMove, Patch,
    PopupKind, PressedState, Props, ServerMessage, Snapshot, SortState, Style,
};
use serde::{Deserialize, Serialize};

/// Hard cap on one wire message. Trees are already bounded by the
/// protocol validator (10k nodes, 100k text bytes), so 4 MiB is
/// generous; anything larger is rejected before JSON parsing.
pub const MAX_WIRE_MESSAGE_LEN: usize = 4 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WireError {
    /// Input exceeded [`MAX_WIRE_MESSAGE_LEN`].
    TooLarge { len: usize, max: usize },
    /// Malformed JSON, unknown `"type"`, unknown enum string, or a
    /// missing/wrong-typed field. Carries serde's message.
    InvalidJson(String),
    /// Encoding a client message failed.
    Encode(String),
}

impl fmt::Display for WireError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            WireError::TooLarge { len, max } => {
                write!(f, "wire message too large: {len} bytes (max {max})")
            }
            WireError::InvalidJson(msg) => write!(f, "invalid wire JSON: {msg}"),
            WireError::Encode(msg) => write!(f, "wire encode failed: {msg}"),
        }
    }
}

impl std::error::Error for WireError {}

// --- Wire mirror types (serde) ---

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
enum WireNodeKind {
    Box,
    Text,
    Image,
    Scroll,
    Stack,
    Input,
    Button,
    List,
    Canvas,
    Video,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
enum WireAxis {
    Horizontal,
    Vertical,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
enum WireAlign {
    Start,
    Center,
    End,
    Stretch,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
enum WireJustify {
    Start,
    Center,
    End,
    SpaceBetween,
    SpaceAround,
}

/// Externally tagged, matching the wire spec exactly:
/// `"Auto"` / `"Fill"` strings, `{"Px":120.0}` / `{"Percent":50.0}`.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
enum WireLength {
    #[default]
    Auto,
    Fill,
    Px(f32),
    Percent(f32),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
enum WireLayoutKind {
    Row,
    Column,
    Stack,
    Grid,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
enum WireEventKind {
    Click,
    Change,
    Submit,
    Focus,
    Blur,
    KeyDown,
    KeyUp,
    Scroll,
    Activate,
}

/// Internally tagged on `"kind"`, matching the wire spec:
/// `{"kind":"None"}`, `{"kind":"Bool","value":true}`,
/// `{"kind":"Number","value":1.5}`, `{"kind":"Text","value":"s"}`,
/// `{"kind":"Key","key":"Enter","modifiers":0}`,
/// `{"kind":"Scroll","x":0.0,"y":0.0}`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind")]
enum WireEventValue {
    None,
    Bool { value: bool },
    Number { value: f64 },
    Text { value: String },
    Key { key: String, modifiers: u8 },
    Scroll { x: f64, y: f64 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
enum WireEventErrorCode {
    UnknownNode,
    UnknownHandler,
    InvalidValue,
    StaleVersion,
    PermissionDenied,
}

/// All `AccessibilityRole` variants, by variant name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
enum WireRole {
    Alert,
    AlertDialog,
    Application,
    Article,
    Banner,
    Blockquote,
    Button,
    Caption,
    Cell,
    Checkbox,
    Code,
    ColumnHeader,
    Combobox,
    Complementary,
    ContentInfo,
    Definition,
    Deletion,
    Dialog,
    Directory,
    Document,
    Emphasis,
    Feed,
    Figure,
    Form,
    Generic,
    Grid,
    GridCell,
    Group,
    Heading,
    Image,
    Insertion,
    Link,
    List,
    ListBox,
    ListItem,
    Log,
    Main,
    Marquee,
    Math,
    Menu,
    MenuBar,
    MenuItem,
    MenuItemCheckbox,
    MenuItemRadio,
    Meter,
    Navigation,
    None,
    Note,
    Option,
    Paragraph,
    Presentation,
    ProgressBar,
    Radio,
    RadioGroup,
    Region,
    Row,
    RowGroup,
    RowHeader,
    Scrollbar,
    Search,
    Searchbox,
    Separator,
    Slider,
    SpinButton,
    Status,
    Strong,
    Subscript,
    Superscript,
    Switch,
    Tab,
    Table,
    TabList,
    TabPanel,
    Term,
    Textbox,
    Time,
    Timer,
    Toolbar,
    Tooltip,
    Tree,
    TreeGrid,
    TreeItem,
    Window,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
enum WireChecked {
    False,
    True,
    Mixed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
enum WirePressed {
    False,
    True,
    Mixed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
enum WireInvalid {
    False,
    True,
    Grammar,
    Spelling,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
enum WireCurrent {
    False,
    True,
    Page,
    Step,
    Location,
    Date,
    Time,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
enum WirePopup {
    Menu,
    ListBox,
    Tree,
    Grid,
    Dialog,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
enum WireLivePoliteness {
    Off,
    Polite,
    Assertive,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
enum WireLiveRelevant {
    Additions,
    Removals,
    Text,
    All,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
enum WireAutoComplete {
    Inline,
    List,
    Both,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
enum WireSort {
    None,
    Ascending,
    Descending,
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
struct WireColor {
    #[serde(default)]
    r: u8,
    #[serde(default)]
    g: u8,
    #[serde(default)]
    b: u8,
    #[serde(default = "default_alpha")]
    a: u8,
}

fn default_alpha() -> u8 {
    255
}

#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
struct WireInsets {
    top: f32,
    right: f32,
    bottom: f32,
    left: f32,
}

/// Defaults mirror `mugen_protocol::Layout::default()`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct WireLayout {
    kind: WireLayoutKind,
    axis: WireAxis,
    align: WireAlign,
    justify: WireJustify,
    gap: f32,
    padding: WireInsets,
    width: WireLength,
    height: WireLength,
    min_width: Option<f32>,
    min_height: Option<f32>,
    max_width: Option<f32>,
    max_height: Option<f32>,
    grow: f32,
    shrink: f32,
}

impl Default for WireLayout {
    fn default() -> Self {
        Self {
            kind: WireLayoutKind::Column,
            axis: WireAxis::Vertical,
            align: WireAlign::Stretch,
            justify: WireJustify::Start,
            gap: 0.0,
            padding: WireInsets::default(),
            width: WireLength::Auto,
            height: WireLength::Auto,
            min_width: None,
            min_height: None,
            max_width: None,
            max_height: None,
            grow: 0.0,
            shrink: 1.0,
        }
    }
}

/// Defaults mirror `mugen_protocol::Style::default()` (opacity 1).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct WireStyle {
    foreground: Option<WireColor>,
    background: Option<WireColor>,
    border: Option<WireColor>,
    border_width: f32,
    radius: f32,
    opacity: f32,
}

impl Default for WireStyle {
    fn default() -> Self {
        Self {
            foreground: None,
            background: None,
            border: None,
            border_width: 0.0,
            radius: 0.0,
            opacity: 1.0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
struct WireProps {
    placeholder: Option<String>,
    value: Option<String>,
    resource: Option<String>,
    /// RFC 6901 JSON Pointer into the Snapshot data model.
    bind: Option<String>,
}

/// Defaults mirror `AccessibilityStates::default()`: booleans false,
/// everything else absent.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
struct WireStates {
    disabled: bool,
    expanded: Option<bool>,
    selected: Option<bool>,
    checked: Option<WireChecked>,
    pressed: Option<WirePressed>,
    required: bool,
    read_only: bool,
    busy: bool,
    invalid: Option<WireInvalid>,
    modal: bool,
    multiline: Option<bool>,
    multiselectable: Option<bool>,
    current: Option<WireCurrent>,
    has_popup: Option<WirePopup>,
    orientation: Option<WireAxis>,
    value_min: Option<f64>,
    value_max: Option<f64>,
    value_now: Option<f64>,
    value_text: Option<String>,
    level: Option<u32>,
    position_in_set: Option<u32>,
    set_size: Option<u32>,
    sort: Option<WireSort>,
    autocomplete: Option<WireAutoComplete>,
    row_count: Option<i32>,
    column_count: Option<i32>,
    row_index: Option<u32>,
    column_index: Option<u32>,
    row_span: Option<u32>,
    column_span: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
struct WireRelationships {
    labelled_by: Vec<u64>,
    described_by: Vec<u64>,
    controls: Vec<u64>,
    owns: Vec<u64>,
    details: Vec<u64>,
    flow_to: Vec<u64>,
    headers: Vec<u64>,
    active_descendant: Option<u64>,
    error_message: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct WireLiveRegion {
    politeness: WireLivePoliteness,
    #[serde(default)]
    atomic: bool,
    #[serde(default)]
    relevant: Vec<WireLiveRelevant>,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
struct WireAccessibility {
    role: Option<WireRole>,
    name: Option<String>,
    description: Option<String>,
    role_description: Option<String>,
    hidden: bool,
    key_shortcuts: Vec<String>,
    states: WireStates,
    relationships: WireRelationships,
    live_region: Option<WireLiveRegion>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct WireEventBinding {
    event: WireEventKind,
    handler: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct WireNode {
    id: u64,
    kind: WireNodeKind,
    #[serde(default)]
    text: String,
    #[serde(default)]
    layout: WireLayout,
    #[serde(default)]
    style: WireStyle,
    #[serde(default)]
    props: WireProps,
    #[serde(default)]
    accessibility: WireAccessibility,
    #[serde(default)]
    events: Vec<WireEventBinding>,
    #[serde(default)]
    children: Vec<WireNode>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
struct WireNodeMove {
    node_id: u64,
    new_parent_id: u64,
}

/// Server -> shell envelope, internally tagged on `"type"`.
/// An unknown `"type"` is a deserialization error.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type")]
enum WireServerMessage {
    Welcome {
        protocol_version: u32,
        app_name: String,
    },
    Snapshot {
        version: u64,
        root: Box<WireNode>,
        /// Optional initial data model (JSON object). Absent in
        /// pre-data-model apps; bound nodes then keep inline text.
        #[serde(default)]
        data: Option<serde_json::Value>,
    },
    /// Set/delete one data-model value at a JSON Pointer path.
    /// `value: null` deletes the key (A2UI v1.0 semantics).
    DataUpdate {
        path: String,
        value: serde_json::Value,
    },
    Patch {
        base_version: u64,
        version: u64,
        #[serde(default)]
        upserts: Vec<WireNode>,
        #[serde(default)]
        deletes: Vec<u64>,
        #[serde(default)]
        moves: Vec<WireNodeMove>,
    },
    EventError {
        event_id: u64,
        code: WireEventErrorCode,
        message: String,
    },
    Ping {
        nonce: u64,
    },
    Pong {
        nonce: u64,
    },
}

/// Shell -> server envelope, internally tagged on `"type"`.
/// `Ping`/`Pong` are transport keepalives, not part of the protocol
/// crate's `ClientMessage`; Pong is encoded by [`encode_pong`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type")]
enum WireClientMessage {
    Hello {
        protocol_version: u32,
        app_id: String,
        shell_version: String,
    },
    Event {
        event_id: u64,
        tree_version: u64,
        node_id: u64,
        kind: WireEventKind,
        value: WireEventValue,
    },
    ResyncRequest {
        have_version: u64,
    },
    EventAck {
        event_id: u64,
    },
}

#[derive(Debug, Serialize)]
struct WirePong {
    #[serde(rename = "type")]
    ty: &'static str,
    nonce: u64,
}

// --- Wire -> protocol conversions (decode direction) ---

impl From<WireNodeKind> for NodeKind {
    fn from(v: WireNodeKind) -> Self {
        match v {
            WireNodeKind::Box => NodeKind::Box,
            WireNodeKind::Text => NodeKind::Text,
            WireNodeKind::Image => NodeKind::Image,
            WireNodeKind::Scroll => NodeKind::Scroll,
            WireNodeKind::Stack => NodeKind::Stack,
            WireNodeKind::Input => NodeKind::Input,
            WireNodeKind::Button => NodeKind::Button,
            WireNodeKind::List => NodeKind::List,
            WireNodeKind::Canvas => NodeKind::Canvas,
            WireNodeKind::Video => NodeKind::Video,
        }
    }
}

impl From<WireAxis> for Axis {
    fn from(v: WireAxis) -> Self {
        match v {
            WireAxis::Horizontal => Axis::Horizontal,
            WireAxis::Vertical => Axis::Vertical,
        }
    }
}

impl From<WireAlign> for Align {
    fn from(v: WireAlign) -> Self {
        match v {
            WireAlign::Start => Align::Start,
            WireAlign::Center => Align::Center,
            WireAlign::End => Align::End,
            WireAlign::Stretch => Align::Stretch,
        }
    }
}

impl From<WireJustify> for Justify {
    fn from(v: WireJustify) -> Self {
        match v {
            WireJustify::Start => Justify::Start,
            WireJustify::Center => Justify::Center,
            WireJustify::End => Justify::End,
            WireJustify::SpaceBetween => Justify::SpaceBetween,
            WireJustify::SpaceAround => Justify::SpaceAround,
        }
    }
}

impl From<WireLength> for Length {
    fn from(v: WireLength) -> Self {
        match v {
            WireLength::Auto => Length::Auto,
            WireLength::Fill => Length::Fill,
            WireLength::Px(px) => Length::Px(px),
            WireLength::Percent(pct) => Length::Percent(pct),
        }
    }
}

impl From<WireLayoutKind> for LayoutKind {
    fn from(v: WireLayoutKind) -> Self {
        match v {
            WireLayoutKind::Row => LayoutKind::Row,
            WireLayoutKind::Column => LayoutKind::Column,
            WireLayoutKind::Stack => LayoutKind::Stack,
            WireLayoutKind::Grid => LayoutKind::Grid,
        }
    }
}

impl From<WireEventKind> for EventKind {
    fn from(v: WireEventKind) -> Self {
        match v {
            WireEventKind::Click => EventKind::Click,
            WireEventKind::Change => EventKind::Change,
            WireEventKind::Submit => EventKind::Submit,
            WireEventKind::Focus => EventKind::Focus,
            WireEventKind::Blur => EventKind::Blur,
            WireEventKind::KeyDown => EventKind::KeyDown,
            WireEventKind::KeyUp => EventKind::KeyUp,
            WireEventKind::Scroll => EventKind::Scroll,
            WireEventKind::Activate => EventKind::Activate,
        }
    }
}

impl From<WireEventValue> for EventValue {
    fn from(v: WireEventValue) -> Self {
        match v {
            WireEventValue::None => EventValue::None,
            WireEventValue::Bool { value } => EventValue::Bool(value),
            WireEventValue::Number { value } => EventValue::Number(value),
            WireEventValue::Text { value } => EventValue::Text(value),
            WireEventValue::Key { key, modifiers } => EventValue::Key { key, modifiers },
            WireEventValue::Scroll { x, y } => EventValue::Scroll { x, y },
        }
    }
}

impl From<WireEventErrorCode> for EventErrorCode {
    fn from(v: WireEventErrorCode) -> Self {
        match v {
            WireEventErrorCode::UnknownNode => EventErrorCode::UnknownNode,
            WireEventErrorCode::UnknownHandler => EventErrorCode::UnknownHandler,
            WireEventErrorCode::InvalidValue => EventErrorCode::InvalidValue,
            WireEventErrorCode::StaleVersion => EventErrorCode::StaleVersion,
            WireEventErrorCode::PermissionDenied => EventErrorCode::PermissionDenied,
        }
    }
}

impl From<WireRole> for AccessibilityRole {
    fn from(v: WireRole) -> Self {
        match v {
            WireRole::Alert => AccessibilityRole::Alert,
            WireRole::AlertDialog => AccessibilityRole::AlertDialog,
            WireRole::Application => AccessibilityRole::Application,
            WireRole::Article => AccessibilityRole::Article,
            WireRole::Banner => AccessibilityRole::Banner,
            WireRole::Blockquote => AccessibilityRole::Blockquote,
            WireRole::Button => AccessibilityRole::Button,
            WireRole::Caption => AccessibilityRole::Caption,
            WireRole::Cell => AccessibilityRole::Cell,
            WireRole::Checkbox => AccessibilityRole::Checkbox,
            WireRole::Code => AccessibilityRole::Code,
            WireRole::ColumnHeader => AccessibilityRole::ColumnHeader,
            WireRole::Combobox => AccessibilityRole::Combobox,
            WireRole::Complementary => AccessibilityRole::Complementary,
            WireRole::ContentInfo => AccessibilityRole::ContentInfo,
            WireRole::Definition => AccessibilityRole::Definition,
            WireRole::Deletion => AccessibilityRole::Deletion,
            WireRole::Dialog => AccessibilityRole::Dialog,
            WireRole::Directory => AccessibilityRole::Directory,
            WireRole::Document => AccessibilityRole::Document,
            WireRole::Emphasis => AccessibilityRole::Emphasis,
            WireRole::Feed => AccessibilityRole::Feed,
            WireRole::Figure => AccessibilityRole::Figure,
            WireRole::Form => AccessibilityRole::Form,
            WireRole::Generic => AccessibilityRole::Generic,
            WireRole::Grid => AccessibilityRole::Grid,
            WireRole::GridCell => AccessibilityRole::GridCell,
            WireRole::Group => AccessibilityRole::Group,
            WireRole::Heading => AccessibilityRole::Heading,
            WireRole::Image => AccessibilityRole::Image,
            WireRole::Insertion => AccessibilityRole::Insertion,
            WireRole::Link => AccessibilityRole::Link,
            WireRole::List => AccessibilityRole::List,
            WireRole::ListBox => AccessibilityRole::ListBox,
            WireRole::ListItem => AccessibilityRole::ListItem,
            WireRole::Log => AccessibilityRole::Log,
            WireRole::Main => AccessibilityRole::Main,
            WireRole::Marquee => AccessibilityRole::Marquee,
            WireRole::Math => AccessibilityRole::Math,
            WireRole::Menu => AccessibilityRole::Menu,
            WireRole::MenuBar => AccessibilityRole::MenuBar,
            WireRole::MenuItem => AccessibilityRole::MenuItem,
            WireRole::MenuItemCheckbox => AccessibilityRole::MenuItemCheckbox,
            WireRole::MenuItemRadio => AccessibilityRole::MenuItemRadio,
            WireRole::Meter => AccessibilityRole::Meter,
            WireRole::Navigation => AccessibilityRole::Navigation,
            WireRole::None => AccessibilityRole::None,
            WireRole::Note => AccessibilityRole::Note,
            WireRole::Option => AccessibilityRole::Option,
            WireRole::Paragraph => AccessibilityRole::Paragraph,
            WireRole::Presentation => AccessibilityRole::Presentation,
            WireRole::ProgressBar => AccessibilityRole::ProgressBar,
            WireRole::Radio => AccessibilityRole::Radio,
            WireRole::RadioGroup => AccessibilityRole::RadioGroup,
            WireRole::Region => AccessibilityRole::Region,
            WireRole::Row => AccessibilityRole::Row,
            WireRole::RowGroup => AccessibilityRole::RowGroup,
            WireRole::RowHeader => AccessibilityRole::RowHeader,
            WireRole::Scrollbar => AccessibilityRole::Scrollbar,
            WireRole::Search => AccessibilityRole::Search,
            WireRole::Searchbox => AccessibilityRole::Searchbox,
            WireRole::Separator => AccessibilityRole::Separator,
            WireRole::Slider => AccessibilityRole::Slider,
            WireRole::SpinButton => AccessibilityRole::SpinButton,
            WireRole::Status => AccessibilityRole::Status,
            WireRole::Strong => AccessibilityRole::Strong,
            WireRole::Subscript => AccessibilityRole::Subscript,
            WireRole::Superscript => AccessibilityRole::Superscript,
            WireRole::Switch => AccessibilityRole::Switch,
            WireRole::Tab => AccessibilityRole::Tab,
            WireRole::Table => AccessibilityRole::Table,
            WireRole::TabList => AccessibilityRole::TabList,
            WireRole::TabPanel => AccessibilityRole::TabPanel,
            WireRole::Term => AccessibilityRole::Term,
            WireRole::Textbox => AccessibilityRole::Textbox,
            WireRole::Time => AccessibilityRole::Time,
            WireRole::Timer => AccessibilityRole::Timer,
            WireRole::Toolbar => AccessibilityRole::Toolbar,
            WireRole::Tooltip => AccessibilityRole::Tooltip,
            WireRole::Tree => AccessibilityRole::Tree,
            WireRole::TreeGrid => AccessibilityRole::TreeGrid,
            WireRole::TreeItem => AccessibilityRole::TreeItem,
            WireRole::Window => AccessibilityRole::Window,
        }
    }
}

impl From<WireChecked> for CheckedState {
    fn from(v: WireChecked) -> Self {
        match v {
            WireChecked::False => CheckedState::False,
            WireChecked::True => CheckedState::True,
            WireChecked::Mixed => CheckedState::Mixed,
        }
    }
}

impl From<WirePressed> for PressedState {
    fn from(v: WirePressed) -> Self {
        match v {
            WirePressed::False => PressedState::False,
            WirePressed::True => PressedState::True,
            WirePressed::Mixed => PressedState::Mixed,
        }
    }
}

impl From<WireInvalid> for InvalidState {
    fn from(v: WireInvalid) -> Self {
        match v {
            WireInvalid::False => InvalidState::False,
            WireInvalid::True => InvalidState::True,
            WireInvalid::Grammar => InvalidState::Grammar,
            WireInvalid::Spelling => InvalidState::Spelling,
        }
    }
}

impl From<WireCurrent> for CurrentState {
    fn from(v: WireCurrent) -> Self {
        match v {
            WireCurrent::False => CurrentState::False,
            WireCurrent::True => CurrentState::True,
            WireCurrent::Page => CurrentState::Page,
            WireCurrent::Step => CurrentState::Step,
            WireCurrent::Location => CurrentState::Location,
            WireCurrent::Date => CurrentState::Date,
            WireCurrent::Time => CurrentState::Time,
        }
    }
}

impl From<WirePopup> for PopupKind {
    fn from(v: WirePopup) -> Self {
        match v {
            WirePopup::Menu => PopupKind::Menu,
            WirePopup::ListBox => PopupKind::ListBox,
            WirePopup::Tree => PopupKind::Tree,
            WirePopup::Grid => PopupKind::Grid,
            WirePopup::Dialog => PopupKind::Dialog,
        }
    }
}

impl From<WireLivePoliteness> for LivePoliteness {
    fn from(v: WireLivePoliteness) -> Self {
        match v {
            WireLivePoliteness::Off => LivePoliteness::Off,
            WireLivePoliteness::Polite => LivePoliteness::Polite,
            WireLivePoliteness::Assertive => LivePoliteness::Assertive,
        }
    }
}

impl From<WireLiveRelevant> for LiveRelevant {
    fn from(v: WireLiveRelevant) -> Self {
        match v {
            WireLiveRelevant::Additions => LiveRelevant::Additions,
            WireLiveRelevant::Removals => LiveRelevant::Removals,
            WireLiveRelevant::Text => LiveRelevant::Text,
            WireLiveRelevant::All => LiveRelevant::All,
        }
    }
}

impl From<WireAutoComplete> for AutoComplete {
    fn from(v: WireAutoComplete) -> Self {
        match v {
            WireAutoComplete::Inline => AutoComplete::Inline,
            WireAutoComplete::List => AutoComplete::List,
            WireAutoComplete::Both => AutoComplete::Both,
        }
    }
}

impl From<WireSort> for SortState {
    fn from(v: WireSort) -> Self {
        match v {
            WireSort::None => SortState::None,
            WireSort::Ascending => SortState::Ascending,
            WireSort::Descending => SortState::Descending,
            WireSort::Other => SortState::Other,
        }
    }
}

impl From<WireColor> for Color {
    fn from(v: WireColor) -> Self {
        Color {
            r: v.r,
            g: v.g,
            b: v.b,
            a: v.a,
        }
    }
}

impl From<WireInsets> for Insets {
    fn from(v: WireInsets) -> Self {
        Insets {
            top: v.top,
            right: v.right,
            bottom: v.bottom,
            left: v.left,
        }
    }
}

impl From<WireLayout> for Layout {
    fn from(v: WireLayout) -> Self {
        Layout {
            kind: v.kind.into(),
            axis: v.axis.into(),
            align: v.align.into(),
            justify: v.justify.into(),
            gap: v.gap,
            padding: v.padding.into(),
            width: v.width.into(),
            height: v.height.into(),
            min_width: v.min_width,
            min_height: v.min_height,
            max_width: v.max_width,
            max_height: v.max_height,
            grow: v.grow,
            shrink: v.shrink,
        }
    }
}

impl From<WireStyle> for Style {
    fn from(v: WireStyle) -> Self {
        Style {
            foreground: v.foreground.map(Into::into),
            background: v.background.map(Into::into),
            border: v.border.map(Into::into),
            border_width: v.border_width,
            radius: v.radius,
            opacity: v.opacity,
        }
    }
}

impl From<WireProps> for Props {
    fn from(v: WireProps) -> Self {
        Props {
            placeholder: v.placeholder,
            value: v.value,
            resource: v.resource,
            bind: v.bind,
        }
    }
}

/// JSON -> protocol data value, depth-bounded so hostile nesting
/// cannot overflow the stack. Excess depth becomes Null; the
/// protocol validator then bounds the result properly.
fn data_from_json(value: serde_json::Value, depth: usize) -> DataValue {
    if depth > 64 {
        return DataValue::Null;
    }
    match value {
        serde_json::Value::Null => DataValue::Null,
        serde_json::Value::Bool(b) => DataValue::Bool(b),
        serde_json::Value::Number(n) => DataValue::Number(n.as_f64().unwrap_or(f64::NAN)),
        serde_json::Value::String(s) => DataValue::Text(s),
        serde_json::Value::Array(items) => DataValue::Array(
            items
                .into_iter()
                .map(|v| data_from_json(v, depth + 1))
                .collect(),
        ),
        serde_json::Value::Object(map) => DataValue::Object(
            map.into_iter()
                .map(|(k, v)| (k, data_from_json(v, depth + 1)))
                .collect(),
        ),
    }
}

impl From<WireStates> for AccessibilityStates {
    fn from(v: WireStates) -> Self {
        AccessibilityStates {
            disabled: v.disabled,
            expanded: v.expanded,
            selected: v.selected,
            checked: v.checked.map(Into::into),
            pressed: v.pressed.map(Into::into),
            required: v.required,
            read_only: v.read_only,
            busy: v.busy,
            invalid: v.invalid.map(Into::into),
            modal: v.modal,
            multiline: v.multiline,
            multiselectable: v.multiselectable,
            current: v.current.map(Into::into),
            has_popup: v.has_popup.map(Into::into),
            orientation: v.orientation.map(Into::into),
            value_min: v.value_min,
            value_max: v.value_max,
            value_now: v.value_now,
            value_text: v.value_text,
            level: v.level,
            position_in_set: v.position_in_set,
            set_size: v.set_size,
            sort: v.sort.map(Into::into),
            autocomplete: v.autocomplete.map(Into::into),
            row_count: v.row_count,
            column_count: v.column_count,
            row_index: v.row_index,
            column_index: v.column_index,
            row_span: v.row_span,
            column_span: v.column_span,
        }
    }
}

impl From<WireRelationships> for AccessibilityRelationships {
    fn from(v: WireRelationships) -> Self {
        AccessibilityRelationships {
            labelled_by: v.labelled_by,
            described_by: v.described_by,
            controls: v.controls,
            owns: v.owns,
            details: v.details,
            flow_to: v.flow_to,
            headers: v.headers,
            active_descendant: v.active_descendant,
            error_message: v.error_message,
        }
    }
}

impl From<WireLiveRegion> for LiveRegion {
    fn from(v: WireLiveRegion) -> Self {
        LiveRegion {
            politeness: v.politeness.into(),
            atomic: v.atomic,
            relevant: v.relevant.into_iter().map(Into::into).collect(),
        }
    }
}

impl From<WireAccessibility> for Accessibility {
    fn from(v: WireAccessibility) -> Self {
        Accessibility {
            role: v.role.map(Into::into),
            name: v.name,
            description: v.description,
            role_description: v.role_description,
            hidden: v.hidden,
            key_shortcuts: v.key_shortcuts,
            states: v.states.into(),
            relationships: v.relationships.into(),
            live_region: v.live_region.map(Into::into),
        }
    }
}

impl From<WireEventBinding> for EventBinding {
    fn from(v: WireEventBinding) -> Self {
        EventBinding {
            event: v.event.into(),
            handler: v.handler,
        }
    }
}

impl From<WireNode> for Node {
    fn from(v: WireNode) -> Self {
        Node {
            id: v.id,
            kind: v.kind.into(),
            text: v.text,
            layout: v.layout.into(),
            style: v.style.into(),
            props: v.props.into(),
            accessibility: v.accessibility.into(),
            events: v.events.into_iter().map(Into::into).collect(),
            children: v.children.into_iter().map(Into::into).collect(),
        }
    }
}

impl From<WireNodeMove> for NodeMove {
    fn from(v: WireNodeMove) -> Self {
        NodeMove {
            node_id: v.node_id,
            new_parent_id: v.new_parent_id,
        }
    }
}

impl From<WireServerMessage> for ServerMessage {
    fn from(v: WireServerMessage) -> Self {
        match v {
            WireServerMessage::Welcome {
                protocol_version,
                app_name,
            } => ServerMessage::Welcome {
                protocol_version,
                app_name,
            },
            WireServerMessage::Snapshot {
                version,
                root,
                data,
            } => ServerMessage::Snapshot(Box::new(Snapshot {
                version,
                root: (*root).into(),
                data: data.map(|v| data_from_json(v, 0)),
            })),
            WireServerMessage::DataUpdate { path, value } => ServerMessage::DataUpdate {
                path,
                value: data_from_json(value, 0),
            },
            WireServerMessage::Patch {
                base_version,
                version,
                upserts,
                deletes,
                moves,
            } => ServerMessage::Patch(Patch {
                base_version,
                version,
                upserts: upserts.into_iter().map(Into::into).collect(),
                deletes,
                moves: moves.into_iter().map(Into::into).collect(),
            }),
            WireServerMessage::EventError {
                event_id,
                code,
                message,
            } => ServerMessage::EventError {
                event_id,
                code: code.into(),
                message,
            },
            WireServerMessage::Ping { nonce } => ServerMessage::Ping { nonce },
            WireServerMessage::Pong { nonce } => ServerMessage::Pong { nonce },
        }
    }
}

impl From<WireClientMessage> for ClientMessage {
    fn from(v: WireClientMessage) -> Self {
        match v {
            WireClientMessage::Hello {
                protocol_version,
                app_id,
                shell_version,
            } => ClientMessage::Hello {
                protocol_version,
                app_id,
                shell_version,
            },
            WireClientMessage::Event {
                event_id,
                tree_version,
                node_id,
                kind,
                value,
            } => ClientMessage::Event(Event {
                event_id,
                tree_version,
                node_id,
                kind: kind.into(),
                value: value.into(),
            }),
            WireClientMessage::ResyncRequest { have_version } => {
                ClientMessage::ResyncRequest { have_version }
            }
            WireClientMessage::EventAck { event_id } => ClientMessage::EventAck { event_id },
        }
    }
}

// --- Protocol -> wire conversions (encode direction) ---

impl From<EventKind> for WireEventKind {
    fn from(v: EventKind) -> Self {
        match v {
            EventKind::Click => WireEventKind::Click,
            EventKind::Change => WireEventKind::Change,
            EventKind::Submit => WireEventKind::Submit,
            EventKind::Focus => WireEventKind::Focus,
            EventKind::Blur => WireEventKind::Blur,
            EventKind::KeyDown => WireEventKind::KeyDown,
            EventKind::KeyUp => WireEventKind::KeyUp,
            EventKind::Scroll => WireEventKind::Scroll,
            EventKind::Activate => WireEventKind::Activate,
        }
    }
}

impl From<&EventValue> for WireEventValue {
    fn from(v: &EventValue) -> Self {
        match v {
            EventValue::None => WireEventValue::None,
            EventValue::Bool(value) => WireEventValue::Bool { value: *value },
            EventValue::Number(value) => WireEventValue::Number { value: *value },
            EventValue::Text(value) => WireEventValue::Text {
                value: value.clone(),
            },
            EventValue::Key { key, modifiers } => WireEventValue::Key {
                key: key.clone(),
                modifiers: *modifiers,
            },
            EventValue::Scroll { x, y } => WireEventValue::Scroll { x: *x, y: *y },
        }
    }
}

impl From<&ClientMessage> for WireClientMessage {
    fn from(v: &ClientMessage) -> Self {
        match v {
            ClientMessage::Hello {
                protocol_version,
                app_id,
                shell_version,
            } => WireClientMessage::Hello {
                protocol_version: *protocol_version,
                app_id: app_id.clone(),
                shell_version: shell_version.clone(),
            },
            ClientMessage::Event(event) => WireClientMessage::Event {
                event_id: event.event_id,
                tree_version: event.tree_version,
                node_id: event.node_id,
                kind: event.kind.into(),
                value: (&event.value).into(),
            },
            ClientMessage::ResyncRequest { have_version } => WireClientMessage::ResyncRequest {
                have_version: *have_version,
            },
            ClientMessage::EventAck { event_id } => WireClientMessage::EventAck {
                event_id: *event_id,
            },
        }
    }
}

// --- Public API ---

fn check_len(text: &str) -> Result<(), WireError> {
    if text.len() > MAX_WIRE_MESSAGE_LEN {
        return Err(WireError::TooLarge {
            len: text.len(),
            max: MAX_WIRE_MESSAGE_LEN,
        });
    }
    Ok(())
}

/// Decode one server -> shell JSON message. Unknown `"type"` values,
/// unknown enum strings, and malformed JSON are `Err`, never panics.
/// The result is NOT yet validated; callers run the protocol
/// validators (via the tree store) before rendering.
pub fn decode_server_message(text: &str) -> Result<ServerMessage, WireError> {
    check_len(text)?;
    let wire: WireServerMessage =
        serde_json::from_str(text).map_err(|e| WireError::InvalidJson(e.to_string()))?;
    Ok(wire.into())
}

/// Encode one shell -> server message as JSON.
pub fn encode_client_message(message: &ClientMessage) -> Result<String, WireError> {
    let wire = WireClientMessage::from(message);
    serde_json::to_string(&wire).map_err(|e| WireError::Encode(e.to_string()))
}

/// Decode one shell -> server JSON message. The shell never receives
/// these in production; this exists for round-trip tests and for
/// debugging captured traffic.
#[allow(dead_code)]
pub fn decode_client_message(text: &str) -> Result<ClientMessage, WireError> {
    check_len(text)?;
    let wire: WireClientMessage =
        serde_json::from_str(text).map_err(|e| WireError::InvalidJson(e.to_string()))?;
    Ok(wire.into())
}

/// Encode a keepalive Pong. Pong is a transport message, not part of
/// the protocol crate's `ClientMessage`, so it gets its own encoder.
pub fn encode_pong(nonce: u64) -> Result<String, WireError> {
    serde_json::to_string(&WirePong { ty: "Pong", nonce })
        .map_err(|e| WireError::Encode(e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use mugen_protocol::validate_snapshot;

    /// A demo-shaped task-list tree, as the Crystal demo app sends it.
    const DEMO_SNAPSHOT: &str = r#"{
        "type": "Snapshot",
        "version": 1,
        "root": {
            "id": 1,
            "kind": "Box",
            "layout": {
                "kind": "Column",
                "axis": "Vertical",
                "align": "Stretch",
                "justify": "Start",
                "gap": 12.0,
                "padding": {"top": 16.0, "right": 16.0, "bottom": 16.0, "left": 16.0},
                "width": "Fill",
                "height": "Fill",
                "grow": 0.0,
                "shrink": 1.0
            },
            "children": [
                {"id": 2, "kind": "Text", "text": "Tasks"},
                {
                    "id": 3,
                    "kind": "Input",
                    "layout": {"height": {"Px": 36.0}},
                    "props": {"placeholder": "New task"},
                    "accessibility": {"name": "New task name"},
                    "events": [{"event": "Change", "handler": "tasks.draft"}]
                },
                {
                    "id": 4,
                    "kind": "Button",
                    "text": "Add",
                    "layout": {"width": {"Px": 120.0}, "height": {"Px": 36.0}},
                    "style": {"background": {"r": 14, "g": 165, "b": 233, "a": 255}},
                    "events": [{"event": "Click", "handler": "tasks.add"}]
                },
                {
                    "id": 5,
                    "kind": "List",
                    "layout": {"kind": "Column", "gap": 8.0},
                    "children": [
                        {"id": 6, "kind": "Text", "text": "Buy milk"},
                        {"id": 7, "kind": "Text", "text": "Ship Mugen"}
                    ]
                }
            ]
        }
    }"#;

    #[test]
    fn demo_snapshot_decodes_and_validates() {
        let message = decode_server_message(DEMO_SNAPSHOT).expect("decode demo snapshot");
        let ServerMessage::Snapshot(snapshot) = message else {
            panic!("expected Snapshot, got {message:?}");
        };
        assert_eq!(snapshot.version, 1);
        assert!(
            validate_snapshot(&snapshot).is_ok(),
            "decoded demo tree must pass protocol validation: {:?}",
            validate_snapshot(&snapshot)
        );
        let root = &snapshot.root;
        assert_eq!(root.id, 1);
        assert_eq!(root.kind, NodeKind::Box);
        assert_eq!(root.layout.kind, LayoutKind::Column);
        assert_eq!(root.layout.gap, 12.0);
        assert_eq!(root.layout.width, Length::Fill);
        assert_eq!(root.children.len(), 4);
        let input = &root.children[1];
        assert_eq!(input.props.placeholder.as_deref(), Some("New task"));
        assert_eq!(input.layout.height, Length::Px(36.0));
        let button = &root.children[2];
        assert_eq!(button.text, "Add");
        assert_eq!(button.events.len(), 1);
        assert_eq!(button.events[0].event, EventKind::Click);
        assert_eq!(button.events[0].handler, "tasks.add");
        assert_eq!(
            button.style.background,
            Some(Color {
                r: 14,
                g: 165,
                b: 233,
                a: 255
            })
        );
        let list = &root.children[3];
        assert_eq!(list.children[0].text, "Buy milk");
    }

    #[test]
    fn missing_subobjects_use_protocol_defaults() {
        let json = r#"{"type":"Snapshot","version":3,"root":{"id":1,"kind":"Box"}}"#;
        let message = decode_server_message(json).expect("decode minimal snapshot");
        let ServerMessage::Snapshot(snapshot) = message else {
            panic!("expected Snapshot, got {message:?}");
        };
        assert_eq!(snapshot.root.layout, Layout::default());
        assert_eq!(snapshot.root.style, Style::default());
        assert_eq!(snapshot.root.props, Props::default());
        assert_eq!(snapshot.root.accessibility, Accessibility::default());
        assert!(snapshot.root.text.is_empty());
        assert!(snapshot.root.events.is_empty());
        assert!(snapshot.root.children.is_empty());
        assert!(validate_snapshot(&snapshot).is_ok());
    }

    #[test]
    fn patch_decodes() {
        let json = r#"{
            "type": "Patch",
            "base_version": 1,
            "version": 2,
            "upserts": [{"id": 7, "kind": "Text", "text": "Ship Mugen v0.1"}],
            "deletes": [6],
            "moves": [{"node_id": 7, "new_parent_id": 1}]
        }"#;
        let message = decode_server_message(json).expect("decode patch");
        let ServerMessage::Patch(patch) = message else {
            panic!("expected Patch, got {message:?}");
        };
        assert_eq!(patch.base_version, 1);
        assert_eq!(patch.version, 2);
        assert_eq!(patch.upserts.len(), 1);
        assert_eq!(patch.upserts[0].id, 7);
        assert_eq!(patch.upserts[0].text, "Ship Mugen v0.1");
        assert_eq!(patch.deletes, vec![6]);
        assert_eq!(
            patch.moves,
            vec![NodeMove {
                node_id: 7,
                new_parent_id: 1
            }]
        );
    }

    #[test]
    fn welcome_ping_and_event_error_decode() {
        let welcome = decode_server_message(
            r#"{"type":"Welcome","protocol_version":1,"app_name":"Demo Tasks"}"#,
        )
        .expect("decode welcome");
        assert_eq!(
            welcome,
            ServerMessage::Welcome {
                protocol_version: 1,
                app_name: "Demo Tasks".to_string()
            }
        );
        let ping = decode_server_message(r#"{"type":"Ping","nonce":42}"#).expect("decode ping");
        assert_eq!(ping, ServerMessage::Ping { nonce: 42 });
        let error = decode_server_message(
            r#"{"type":"EventError","event_id":9,"code":"UnknownNode","message":"no such node"}"#,
        )
        .expect("decode event error");
        assert_eq!(
            error,
            ServerMessage::EventError {
                event_id: 9,
                code: EventErrorCode::UnknownNode,
                message: "no such node".to_string()
            }
        );
    }

    #[test]
    fn event_encode_round_trips() {
        let values = [
            EventValue::None,
            EventValue::Bool(true),
            EventValue::Number(1.5),
            EventValue::Text("hello".to_string()),
            EventValue::Key {
                key: "Enter".to_string(),
                modifiers: 0,
            },
            EventValue::Scroll { x: 0.0, y: -12.5 },
        ];
        for (i, value) in values.into_iter().enumerate() {
            let message = ClientMessage::Event(Event {
                event_id: (i as u64) + 1,
                tree_version: 7,
                node_id: 4,
                kind: EventKind::Click,
                value,
            });
            let encoded = encode_client_message(&message).expect("encode event");
            let decoded = decode_client_message(&encoded).expect("decode event");
            assert_eq!(decoded, message, "round-trip failed for {encoded}");
        }
        // The exact wire shape for a Click with no value.
        let click = ClientMessage::Event(Event {
            event_id: 1,
            tree_version: 1,
            node_id: 4,
            kind: EventKind::Click,
            value: EventValue::None,
        });
        assert_eq!(
            encode_client_message(&click).expect("encode click"),
            r#"{"type":"Event","event_id":1,"tree_version":1,"node_id":4,"kind":"Click","value":{"kind":"None"}}"#
        );
    }

    #[test]
    fn hello_resync_ack_and_pong_encode() {
        let hello = ClientMessage::Hello {
            protocol_version: 1,
            app_id: "127.0.0.1:4000".to_string(),
            shell_version: "0.1.0".to_string(),
        };
        assert_eq!(
            encode_client_message(&hello).expect("encode hello"),
            r#"{"type":"Hello","protocol_version":1,"app_id":"127.0.0.1:4000","shell_version":"0.1.0"}"#
        );
        assert_eq!(
            encode_client_message(&ClientMessage::ResyncRequest { have_version: 5 })
                .expect("encode resync"),
            r#"{"type":"ResyncRequest","have_version":5}"#
        );
        assert_eq!(
            encode_client_message(&ClientMessage::EventAck { event_id: 3 }).expect("encode ack"),
            r#"{"type":"EventAck","event_id":3}"#
        );
        assert_eq!(
            encode_pong(42).expect("encode pong"),
            r#"{"type":"Pong","nonce":42}"#
        );
    }

    #[test]
    fn malformed_json_is_rejected() {
        assert!(decode_server_message("{not json").is_err());
        assert!(decode_server_message("").is_err());
        assert!(decode_server_message(r#"{"type":"Snapshot"}"#).is_err());
        assert!(decode_server_message(r#"{"version":1,"root":{"id":1,"kind":"Box"}}"#).is_err());
        assert!(decode_server_message(r#"{"type":"Banana"}"#).is_err());
        assert!(decode_server_message(r#"[1,2,3]"#).is_err());
    }

    #[test]
    fn unknown_node_kind_is_rejected() {
        let json = r#"{"type":"Snapshot","version":1,"root":{"id":1,"kind":"Banana"}}"#;
        assert!(decode_server_message(json).is_err());
        let json = r#"{"type":"Snapshot","version":1,"root":{"id":1,"kind":"Box","children":[{"id":2,"kind":"Widget"}]}}"#;
        assert!(decode_server_message(json).is_err());
    }

    #[test]
    fn length_variants_decode() {
        let cases = [
            (r#""Auto""#, Length::Auto),
            (r#""Fill""#, Length::Fill),
            (r#"{"Px":120.0}"#, Length::Px(120.0)),
            (r#"{"Percent":50.0}"#, Length::Percent(50.0)),
        ];
        for (wire, expected) in cases {
            let json = format!(
                r#"{{"type":"Snapshot","version":1,"root":{{"id":1,"kind":"Box","layout":{{"width":{wire}}}}}}}"#
            );
            let message = decode_server_message(&json).expect("decode length");
            let ServerMessage::Snapshot(snapshot) = message else {
                panic!("expected Snapshot, got {message:?}");
            };
            assert_eq!(snapshot.root.layout.width, expected, "wire: {wire}");
        }
        let bad = r#"{"type":"Snapshot","version":1,"root":{"id":1,"kind":"Box","layout":{"width":{"Em":2.0}}}}"#;
        assert!(decode_server_message(bad).is_err());
    }

    // --- Golden vectors (P0-1): shared Rust <-> Crystal examples ---
    //
    // The files under docs/golden/ are the contract both sides code
    // against. Server -> client files must decode into protocol
    // types (and the Snapshot must validate); client -> server
    // files must re-encode to an equivalent JSON value (compared
    // as parsed values, not bytes — key order may differ).

    const GOLDEN_HELLO: &str = include_str!("../../../docs/golden/hello.json");
    const GOLDEN_WELCOME: &str = include_str!("../../../docs/golden/welcome.json");
    const GOLDEN_SNAPSHOT: &str = include_str!("../../../docs/golden/snapshot-demo.json");
    const GOLDEN_PATCH: &str = include_str!("../../../docs/golden/patch-toggle.json");
    const GOLDEN_EVENT: &str = include_str!("../../../docs/golden/event-click.json");
    const GOLDEN_RESYNC: &str = include_str!("../../../docs/golden/resync-request.json");
    const GOLDEN_DATA_UPDATE: &str = include_str!("../../../docs/golden/data-update.json");

    fn find_node(node: &Node, id: u64) -> Option<&Node> {
        if node.id == id {
            return Some(node);
        }
        node.children.iter().find_map(|child| find_node(child, id))
    }

    #[test]
    fn golden_server_messages_decode() {
        let welcome = decode_server_message(GOLDEN_WELCOME).expect("decode golden welcome");
        assert_eq!(
            welcome,
            ServerMessage::Welcome {
                protocol_version: 1,
                app_name: "Demo Tasks".to_string()
            }
        );

        let snapshot_msg = decode_server_message(GOLDEN_SNAPSHOT).expect("decode golden snapshot");
        let ServerMessage::Snapshot(snapshot) = snapshot_msg else {
            panic!("expected Snapshot, got {snapshot_msg:?}");
        };
        assert_eq!(snapshot.version, 1);
        assert!(
            validate_snapshot(&snapshot).is_ok(),
            "golden snapshot must pass protocol validation: {:?}",
            validate_snapshot(&snapshot)
        );
        let root = &snapshot.root;
        assert_eq!(root.id, 1);
        // Header (2) with title (3) and status (4).
        let header = find_node(root, 2).expect("header node");
        assert_eq!(
            header.children.iter().map(|c| c.id).collect::<Vec<_>>(),
            vec![3, 4]
        );
        assert_eq!(find_node(root, 3).expect("title").text, "MUGEN TASKS");
        assert_eq!(find_node(root, 4).expect("status").text, "LIVE - 3 TASKS");
        // Composer (5) with Input (6) and Add Button (7).
        let input = find_node(root, 6).expect("input node");
        assert_eq!(input.kind, NodeKind::Input);
        assert_eq!(input.props.placeholder.as_deref(), Some("New task"));
        let add = find_node(root, 7).expect("add button");
        assert_eq!(add.events[0].handler, "tasks.add");
        // Task cards 110/120/130 with toggle buttons 111/121/131.
        for card_id in [110, 120, 130] {
            assert!(find_node(root, card_id).is_some(), "card {card_id}");
        }
        assert_eq!(find_node(root, 111).expect("toggle 1").text, "DONE");
        assert_eq!(find_node(root, 121).expect("toggle 2").text, "TODO");
        assert_eq!(
            find_node(root, 122).expect("title 2").text,
            "Run the demo app server"
        );
        assert_eq!(find_node(root, 8).expect("footer").text, "1 OF 3 DONE");

        let patch_msg = decode_server_message(GOLDEN_PATCH).expect("decode golden patch");
        let ServerMessage::Patch(patch) = patch_msg else {
            panic!("expected Patch, got {patch_msg:?}");
        };
        assert_eq!(patch.base_version, 1);
        assert_eq!(patch.version, 2);
        assert_eq!(
            patch.upserts.iter().map(|n| n.id).collect::<Vec<_>>(),
            vec![120, 4, 8]
        );
        assert!(patch.deletes.is_empty());
        assert!(patch.moves.is_empty());
    }

    #[test]
    fn golden_patch_applies_to_golden_snapshot() {
        use crate::tree_store::TreeStore;
        let ServerMessage::Snapshot(snapshot) =
            decode_server_message(GOLDEN_SNAPSHOT).expect("decode golden snapshot")
        else {
            panic!("expected Snapshot");
        };
        let mut store = TreeStore::from_snapshot(*snapshot).expect("store from snapshot");
        let ServerMessage::Patch(patch) =
            decode_server_message(GOLDEN_PATCH).expect("decode golden patch")
        else {
            panic!("expected Patch");
        };
        store.apply_patch(patch).expect("apply golden patch");
        assert_eq!(store.version(), 2);
        assert_eq!(
            find_node(store.root(), 121).expect("toggle 2").text,
            "DONE",
            "task 2 toggled done"
        );
        assert_eq!(find_node(store.root(), 123).expect("state 2").text, "DONE");
        assert_eq!(
            find_node(store.root(), 8).expect("footer").text,
            "2 OF 3 DONE"
        );
    }

    #[test]
    fn golden_client_messages_reencode_equivalently() {
        for (name, text) in [
            ("hello.json", GOLDEN_HELLO),
            ("event-click.json", GOLDEN_EVENT),
            ("resync-request.json", GOLDEN_RESYNC),
        ] {
            let decoded =
                decode_client_message(text).unwrap_or_else(|e| panic!("decode golden {name}: {e}"));
            let reencoded = encode_client_message(&decoded)
                .unwrap_or_else(|e| panic!("re-encode golden {name}: {e}"));
            let original_value: serde_json::Value =
                serde_json::from_str(text).expect("golden file is valid JSON");
            let reencoded_value: serde_json::Value =
                serde_json::from_str(&reencoded).expect("re-encoded output is valid JSON");
            assert_eq!(
                reencoded_value, original_value,
                "golden {name} must re-encode equivalently"
            );
        }
        // And the decoded forms are the expected protocol values.
        assert_eq!(
            decode_client_message(GOLDEN_HELLO).expect("hello"),
            ClientMessage::Hello {
                protocol_version: 1,
                app_id: "127.0.0.1:4000".to_string(),
                shell_version: "0.1.0".to_string()
            }
        );
        assert_eq!(
            decode_client_message(GOLDEN_EVENT).expect("event"),
            ClientMessage::Event(Event {
                event_id: 1,
                tree_version: 1,
                node_id: 121,
                kind: EventKind::Click,
                value: EventValue::None
            })
        );
        assert_eq!(
            decode_client_message(GOLDEN_RESYNC).expect("resync"),
            ClientMessage::ResyncRequest { have_version: 1 }
        );
    }

    #[test]
    fn golden_data_update_decodes() {
        let message = decode_server_message(GOLDEN_DATA_UPDATE).expect("decode golden data update");
        assert_eq!(
            message,
            ServerMessage::DataUpdate {
                path: "/status".to_string(),
                value: DataValue::Text("LIVE - 2 OF 3 DONE".to_string()),
            }
        );
        // Null deletes; nested values map structurally.
        let delete =
            decode_server_message(r#"{"type":"DataUpdate","path":"/status","value":null}"#)
                .expect("decode delete");
        assert_eq!(
            delete,
            ServerMessage::DataUpdate {
                path: "/status".to_string(),
                value: DataValue::Null,
            }
        );
        let nested = decode_server_message(
            r#"{"type":"DataUpdate","path":"/tasks","value":[{"title":"Buy milk","done":true}]}"#,
        )
        .expect("decode nested");
        let ServerMessage::DataUpdate { value, .. } = nested else {
            panic!("expected DataUpdate, got {nested:?}");
        };
        assert_eq!(
            value.get_pointer("/0/title"),
            Some(&DataValue::Text("Buy milk".into()))
        );
    }

    #[test]
    fn bound_snapshot_decodes_with_data_and_bind() {
        let json = r#"{
            "type": "Snapshot", "version": 1,
            "data": {"status": "LIVE", "count": 3},
            "root": {"id": 1, "kind": "Box", "children": [
                {"id": 2, "kind": "Text", "text": "placeholder", "props": {"bind": "/status"}}
            ]}
        }"#;
        let message = decode_server_message(json).expect("decode bound snapshot");
        let ServerMessage::Snapshot(snapshot) = message else {
            panic!("expected Snapshot, got {message:?}");
        };
        assert!(validate_snapshot(&snapshot).is_ok());
        assert_eq!(
            snapshot.root.children[0].props.bind.as_deref(),
            Some("/status")
        );
        let data = snapshot.data.expect("data model present");
        assert_eq!(
            data.get_pointer("/status"),
            Some(&DataValue::Text("LIVE".into()))
        );
        assert_eq!(data.get_pointer("/count"), Some(&DataValue::Number(3.0)));
        // Pre-data-model snapshots still decode (backward compatible).
        let old = decode_server_message(
            r#"{"type":"Snapshot","version":1,"root":{"id":1,"kind":"Box"}}"#,
        )
        .expect("decode old snapshot");
        let ServerMessage::Snapshot(old) = old else {
            panic!("expected Snapshot, got {old:?}");
        };
        assert_eq!(old.data, None);
    }

    #[test]
    fn oversized_input_is_rejected() {
        let big = " ".repeat(MAX_WIRE_MESSAGE_LEN + 1);
        assert_eq!(
            decode_server_message(&big),
            Err(WireError::TooLarge {
                len: MAX_WIRE_MESSAGE_LEN + 1,
                max: MAX_WIRE_MESSAGE_LEN
            })
        );
    }
}
