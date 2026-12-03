use serde::{Deserialize, Serialize};

use crate::RectPt;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FieldKind {
    Text,
    Checkbox,
    Radio,
    Combo,
    List,
    PushButton,
    Signature,
}

/// The value of a field as the UI sees it; `None` when the stored `/V` has an unusable type.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum FieldValue {
    Text { text: String },
    Checked { on: bool },
    Choice { values: Vec<String> },
    None,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ChoiceOption {
    pub export: String,
    pub label: String,
}

/// One widget of a field on a page (a field with several widgets lists each one).
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FormFieldInfo {
    /// Object number of the terminal field dictionary.
    pub field: u32,
    /// Object number of this widget annotation.
    pub widget: u32,
    /// The fully qualified name (`parent.child`).
    pub name: String,
    pub kind: FieldKind,
    /// In displayed page points (top-left origin).
    pub rect: RectPt,
    pub value: FieldValue,
    pub options: Vec<ChoiceOption>,
    /// Checkbox and radio widgets: the name of this widget's "on" appearance state.
    pub on_state: Option<String>,
    pub read_only: bool,
    pub required: bool,
    pub multiline: bool,
    pub password: bool,
    pub comb: bool,
    pub max_len: Option<u32>,
    /// `/Q`: 0 left, 1 centre, 2 right.
    pub align: u8,
    pub multi_select: bool,
    /// A combo box that accepts typed text.
    pub editable: bool,
    /// Rank in the page's tab order (`/Tabs`: rows by default).
    pub tab: u32,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FormInfo {
    pub fields: u32,
    pub widgets: u32,
    /// The form has XFA data: values are not recalculated.
    pub xfa: bool,
    pub has_signature_fields: bool,
}

/// A fill: the terminal field's object number and its new value. Unknown JSON fields are refused.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FieldPatch {
    pub field: u32,
    pub value: FieldValue,
}
