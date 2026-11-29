//! Configuration file support for reformat presets
//!
//! Presets are named transformation pipelines defined in `reformat.json`.
//! Each preset specifies an ordered list of steps and per-step settings.

use std::collections::HashMap;

use serde::Deserialize;

use crate::ascii::AsciiOptions;
use crate::case::CaseFormat;
use crate::converter::{CaseConverter, ConvertOptions};
use crate::emoji::EmojiOptions;
use crate::endings::{EndingsOptions, LineEnding};
use crate::group::GroupOptions;
use crate::header::HeaderOptions;
use crate::indent::{IndentOptions, IndentStyle};
use crate::rename::{CaseTransform, RenameOptions, SpaceReplace, TimestampFormat};
use crate::replace::{ReplaceOptions, ReplacePattern};
use crate::todo::TodoOptions;
use crate::whitespace::WhitespaceOptions;

/// Root configuration: a map of preset names to preset definitions.
pub type ReformatConfig = HashMap<String, Preset>;

/// The JSON Schema of `reformat.json`. A top-level `$schema` key, which
/// editors use to find it, is allowed and ignored.
#[cfg(feature = "schema")]
pub fn json_schema() -> serde_json::Value {
    let mut schema = schemars::schema_for!(ReformatConfig);
    schema.insert("title".into(), "reformat.json".into());
    schema.insert(
        "properties".into(),
        serde_json::json!({ "$schema": { "type": "string" } }),
    );
    schema.to_value()
}

/// A named preset defining an ordered list of transformation steps.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Preset {
    /// Ordered steps. A name takes its config from the field of that name; an
    /// object `{"use": NAME, ...}` carries its own. Valid names: [`VALID_STEPS`].
    pub steps: Vec<StepEntry>,
    /// Extensions for every step that leaves `file_extensions` unset.
    #[serde(default)]
    pub file_extensions: Option<Vec<String>>,
    /// Recursion for every step that leaves `recursive` unset.
    #[serde(default)]
    pub recursive: Option<bool>,
    /// Globs added to `--include` for every step.
    #[serde(default)]
    pub include: Vec<String>,
    /// Globs added to `--exclude` for every step.
    #[serde(default)]
    pub exclude: Vec<String>,
    #[serde(default)]
    pub rename: Option<RenameConfig>,
    #[serde(default)]
    pub emojis: Option<EmojiConfig>,
    #[serde(default)]
    pub clean: Option<CleanConfig>,
    #[serde(default)]
    pub convert: Option<ConvertConfig>,
    #[serde(default)]
    pub group: Option<GroupConfig>,
    #[serde(default)]
    pub endings: Option<EndingsConfig>,
    #[serde(default)]
    pub indent: Option<IndentConfig>,
    #[serde(default)]
    pub replace: Option<ReplaceConfig>,
    #[serde(default)]
    pub header: Option<HeaderConfig>,
    #[serde(default)]
    pub editorconfig: Option<EditorConfigConfig>,
    #[serde(default)]
    pub todo: Option<TodoConfig>,
    #[serde(default)]
    pub ascii: Option<AsciiConfig>,
}

/// One entry of [`Preset::steps`].
#[derive(Debug, Clone)]
pub enum StepEntry {
    /// A step name. Its config is the preset's field of that name.
    Named(String),
    /// A step with its own config, written `{"use": NAME, ...}`.
    Inline(Box<StepSpec>),
}

impl StepEntry {
    /// The step name.
    pub fn name(&self) -> &str {
        match self {
            StepEntry::Named(name) => name,
            StepEntry::Inline(spec) => spec.name(),
        }
    }
}

impl From<&str> for StepEntry {
    fn from(name: &str) -> Self {
        StepEntry::Named(name.to_string())
    }
}

impl PartialEq<&str> for StepEntry {
    fn eq(&self, other: &&str) -> bool {
        self.name() == *other
    }
}

impl<'de> Deserialize<'de> for StepEntry {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        use serde::de::Error;
        match serde_json::Value::deserialize(deserializer)? {
            serde_json::Value::String(name) => Ok(StepEntry::Named(name)),
            serde_json::Value::Object(mut fields) => {
                let name = match fields.remove("use") {
                    Some(serde_json::Value::String(name)) => name,
                    _ => {
                        return Err(D::Error::custom(
                            "a step object needs a \"use\" key naming the step",
                        ))
                    }
                };
                StepSpec::from_value(&name, serde_json::Value::Object(fields))
                    .map(|spec| StepEntry::Inline(Box::new(spec)))
                    .map_err(D::Error::custom)
            }
            _ => Err(D::Error::custom(
                "a step is a name, or an object with a \"use\" key",
            )),
        }
    }
}

/// A step name, or an object whose `use` names the step and whose other keys
/// are that step's config.
#[cfg(feature = "schema")]
impl schemars::JsonSchema for StepEntry {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "StepEntry".into()
    }

    fn json_schema(generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
        fn inline<T: schemars::JsonSchema>(
            name: &str,
            generator: &mut schemars::SchemaGenerator,
        ) -> serde_json::Value {
            let mut schema = T::json_schema(generator);
            let object = schema.ensure_object();
            if let Some(props) = object
                .entry("properties")
                .or_insert_with(|| serde_json::json!({}))
                .as_object_mut()
            {
                props.insert("use".into(), serde_json::json!({ "const": name }));
            }
            if let Some(required) = object
                .entry("required")
                .or_insert_with(|| serde_json::json!([]))
                .as_array_mut()
            {
                required.push(serde_json::json!("use"));
            }
            schema.to_value()
        }
        let g = generator;
        let objects = vec![
            inline::<RenameConfig>("rename", g),
            inline::<EmojiConfig>("emojis", g),
            inline::<CleanConfig>("clean", g),
            inline::<ConvertConfig>("convert", g),
            inline::<GroupConfig>("group", g),
            inline::<EndingsConfig>("endings", g),
            inline::<IndentConfig>("indent", g),
            inline::<ReplaceConfig>("replace", g),
            inline::<HeaderConfig>("header", g),
            inline::<EditorConfigConfig>("editorconfig", g),
            inline::<TodoConfig>("todo", g),
            inline::<AsciiConfig>("ascii", g),
        ];
        schemars::json_schema!({
            "description": "A step name, or an object whose \"use\" names the step and whose other keys are its config",
            "oneOf": [
                { "type": "string", "enum": VALID_STEPS },
                { "oneOf": objects },
            ],
        })
    }
}

/// Evaluates `$body` with `$c` bound to the config of any [`StepSpec`].
macro_rules! each_config {
    ($spec:expr, $c:ident => $body:expr) => {
        match $spec {
            StepSpec::Rename($c) => $body,
            StepSpec::Emojis($c) => $body,
            StepSpec::Clean($c) => $body,
            StepSpec::Convert($c) => $body,
            StepSpec::Group($c) => $body,
            StepSpec::Endings($c) => $body,
            StepSpec::Indent($c) => $body,
            StepSpec::Replace($c) => $body,
            StepSpec::Header($c) => $body,
            StepSpec::Editorconfig($c) => $body,
            StepSpec::Todo($c) => $body,
            StepSpec::Ascii($c) => $body,
        }
    };
}

/// A step and the config it runs with.
#[derive(Debug, Clone)]
pub enum StepSpec {
    Rename(RenameConfig),
    Emojis(EmojiConfig),
    Clean(CleanConfig),
    Convert(ConvertConfig),
    Group(GroupConfig),
    Endings(EndingsConfig),
    Indent(IndentConfig),
    Replace(ReplaceConfig),
    Header(HeaderConfig),
    Editorconfig(EditorConfigConfig),
    Todo(TodoConfig),
    Ascii(AsciiConfig),
}

impl StepSpec {
    /// Parses the config of the step `name` from `value`.
    pub fn from_value(name: &str, value: serde_json::Value) -> crate::Result<Self> {
        fn parse<T: serde::de::DeserializeOwned>(
            name: &str,
            value: serde_json::Value,
        ) -> crate::Result<T> {
            serde_json::from_value(value).map_err(|e| anyhow::anyhow!("step '{}': {}", name, e))
        }
        Ok(match name {
            "rename" => StepSpec::Rename(parse(name, value)?),
            "emojis" => StepSpec::Emojis(parse(name, value)?),
            "clean" => StepSpec::Clean(parse(name, value)?),
            "convert" => StepSpec::Convert(parse(name, value)?),
            "group" => StepSpec::Group(parse(name, value)?),
            "endings" => StepSpec::Endings(parse(name, value)?),
            "indent" => StepSpec::Indent(parse(name, value)?),
            "replace" => StepSpec::Replace(parse(name, value)?),
            "header" => StepSpec::Header(parse(name, value)?),
            "editorconfig" => StepSpec::Editorconfig(parse(name, value)?),
            "todo" => StepSpec::Todo(parse(name, value)?),
            "ascii" => StepSpec::Ascii(parse(name, value)?),
            other => anyhow::bail!(
                "unknown step '{}'. Valid steps: {}",
                other,
                VALID_STEPS.join(", ")
            ),
        })
    }

    /// The step name, as used in presets.
    pub fn name(&self) -> &'static str {
        match self {
            StepSpec::Rename(_) => "rename",
            StepSpec::Emojis(_) => "emojis",
            StepSpec::Clean(_) => "clean",
            StepSpec::Convert(_) => "convert",
            StepSpec::Group(_) => "group",
            StepSpec::Endings(_) => "endings",
            StepSpec::Indent(_) => "indent",
            StepSpec::Replace(_) => "replace",
            StepSpec::Header(_) => "header",
            StepSpec::Editorconfig(_) => "editorconfig",
            StepSpec::Todo(_) => "todo",
            StepSpec::Ascii(_) => "ascii",
        }
    }

    /// False for the steps that change paths: they run on their own.
    pub fn is_content(&self) -> bool {
        !matches!(self, StepSpec::Rename(_) | StepSpec::Group(_))
    }

    /// True if the step's changes need review, so it refuses uncommitted work.
    pub fn needs_clean_tree(&self) -> bool {
        matches!(
            self,
            StepSpec::Rename(_)
                | StepSpec::Group(_)
                | StepSpec::Convert(_)
                | StepSpec::Replace(_)
                | StepSpec::Todo(_)
        )
    }

    fn recursive_mut(&mut self) -> &mut Option<bool> {
        each_config!(self, c => &mut c.recursive)
    }

    /// The file selector the step filters by: extensions, or for `todo`, file
    /// names. `None` for steps that select by other means.
    fn selector_mut(&mut self) -> Option<&mut Option<Vec<String>>> {
        match self {
            StepSpec::Rename(c) => Some(&mut c.file_extensions),
            StepSpec::Emojis(c) => Some(&mut c.file_extensions),
            StepSpec::Clean(c) => Some(&mut c.file_extensions),
            StepSpec::Convert(c) => Some(&mut c.file_extensions),
            StepSpec::Endings(c) => Some(&mut c.file_extensions),
            StepSpec::Indent(c) => Some(&mut c.file_extensions),
            StepSpec::Replace(c) => Some(&mut c.file_extensions),
            StepSpec::Header(c) => Some(&mut c.file_extensions),
            StepSpec::Todo(c) => Some(&mut c.file_names),
            StepSpec::Ascii(c) => Some(&mut c.file_extensions),
            StepSpec::Group(_) | StepSpec::Editorconfig(_) => None,
        }
    }

    /// The `recursive` setting the config resolves to. Unset means recursive.
    pub fn recursive(&self) -> bool {
        each_config!(self, c => c.recursive).unwrap_or(true)
    }

    /// Lets the step accept any file when it sets no selector of its own, so
    /// `--include Makefile` reaches `Makefile`: the globs do the selecting.
    pub fn widen_for_include(&mut self) {
        if let Some(selector) = self.selector_mut() {
            selector.get_or_insert_with(Vec::new);
        }
    }
}

impl Preset {
    /// The step names, in order.
    pub fn step_names(&self) -> Vec<String> {
        self.steps.iter().map(|s| s.name().to_string()).collect()
    }

    /// Validates the steps and returns each with the config it runs with.
    ///
    /// A named step takes the preset's field of that name, or its defaults.
    /// The preset-level `file_extensions` and `recursive` then fill whatever
    /// each step leaves unset. `todo` selects by file name and is not given
    /// the preset's extensions.
    pub fn resolve(&self, label: &str) -> crate::Result<Vec<StepSpec>> {
        validate_steps(label, &self.step_names())?;
        let mut specs = Vec::with_capacity(self.steps.len());
        for entry in &self.steps {
            let mut spec = match entry {
                StepEntry::Inline(spec) => (**spec).clone(),
                StepEntry::Named(name) => self.named(name),
            };
            if let Some(v) = self.recursive {
                spec.recursive_mut().get_or_insert(v);
            }
            if let (Some(v), false) = (&self.file_extensions, matches!(spec, StepSpec::Todo(_))) {
                if let Some(selector) = spec.selector_mut() {
                    selector.get_or_insert_with(|| v.clone());
                }
            }
            specs.push(spec);
        }
        Ok(specs)
    }

    /// The step `name` with the preset's config for it, or its defaults.
    fn named(&self, name: &str) -> StepSpec {
        fn or_default<T: Clone + Default>(c: &Option<T>) -> T {
            c.clone().unwrap_or_default()
        }
        match name {
            "rename" => StepSpec::Rename(or_default(&self.rename)),
            "emojis" => StepSpec::Emojis(or_default(&self.emojis)),
            "clean" => StepSpec::Clean(or_default(&self.clean)),
            "convert" => StepSpec::Convert(or_default(&self.convert)),
            "group" => StepSpec::Group(or_default(&self.group)),
            "endings" => StepSpec::Endings(or_default(&self.endings)),
            "indent" => StepSpec::Indent(or_default(&self.indent)),
            "replace" => StepSpec::Replace(or_default(&self.replace)),
            "header" => StepSpec::Header(or_default(&self.header)),
            "editorconfig" => StepSpec::Editorconfig(or_default(&self.editorconfig)),
            "todo" => StepSpec::Todo(or_default(&self.todo)),
            "ascii" => StepSpec::Ascii(or_default(&self.ascii)),
            _ => unreachable!("validate_steps rejects unknown names"),
        }
    }
}

/// Valid step names for presets.
pub const VALID_STEPS: &[&str] = &[
    "rename",
    "emojis",
    "clean",
    "convert",
    "group",
    "endings",
    "indent",
    "replace",
    "header",
    "editorconfig",
    "todo",
    "ascii",
];

/// Validate that all steps in a preset are recognized.
pub fn validate_steps(preset_name: &str, steps: &[String]) -> crate::Result<()> {
    for step in steps {
        if !VALID_STEPS.contains(&step.as_str()) {
            anyhow::bail!(
                "preset '{}': unknown step '{}'. Valid steps: {}",
                preset_name,
                step,
                VALID_STEPS.join(", ")
            );
        }
    }
    // Each group step records its moves in the same file, so a second one
    // always fails after the first has moved files.
    if steps.iter().filter(|s| *s == "group").count() > 1 {
        anyhow::bail!("preset '{}': only one group step is allowed", preset_name);
    }
    Ok(())
}

/// Configuration for the rename step.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RenameConfig {
    pub case_transform: Option<String>,
    pub space_replace: Option<String>,
    pub recursive: Option<bool>,
    pub include_symlinks: Option<bool>,
    pub add_prefix: Option<String>,
    pub remove_prefix: Option<String>,
    pub add_suffix: Option<String>,
    pub remove_suffix: Option<String>,
    /// Two entries: the prefix to match and its replacement.
    pub replace_prefix: Option<Vec<String>>,
    /// Two entries: the suffix to match and its replacement.
    pub replace_suffix: Option<Vec<String>>,
    /// "long" (YYYYMMDD) or "short" (YYMMDD).
    pub timestamp: Option<String>,
    /// Two entries: a regex matched against the whole name, and its
    /// replacement. Applied before the other transforms.
    pub regex: Option<Vec<String>>,
    /// Rename directories as well as files.
    pub dirs: Option<bool>,
    /// Only rename files with these extensions. Applied by the caller that
    /// selects files; `RenameOptions` has no extension filter.
    pub file_extensions: Option<Vec<String>>,
}

impl RenameConfig {
    /// Parses `case_transform`, rejecting unrecognised values.
    ///
    /// An unknown value used to fall through to `CaseTransform::None`, so a
    /// typo such as `"lowercse"` silently disabled the transform with no
    /// diagnostic at all.
    pub fn parse_case_transform(&self) -> crate::Result<Option<CaseTransform>> {
        match self.case_transform.as_deref() {
            None => Ok(None),
            Some("lowercase") => Ok(Some(CaseTransform::Lowercase)),
            Some("uppercase") => Ok(Some(CaseTransform::Uppercase)),
            Some("capitalize") => Ok(Some(CaseTransform::Capitalize)),
            Some("none") => Ok(Some(CaseTransform::None)),
            Some(other) => anyhow::bail!(
                "unknown rename.case_transform '{}'. Valid values: lowercase, uppercase, capitalize, none",
                other
            ),
        }
    }

    /// Parses `space_replace`, rejecting unrecognised values.
    pub fn parse_space_replace(&self) -> crate::Result<Option<SpaceReplace>> {
        match self.space_replace.as_deref() {
            None => Ok(None),
            Some("underscore") => Ok(Some(SpaceReplace::Underscore)),
            Some("hyphen") => Ok(Some(SpaceReplace::Hyphen)),
            Some("none") => Ok(Some(SpaceReplace::None)),
            Some(other) => anyhow::bail!(
                "unknown rename.space_replace '{}'. Valid values: underscore, hyphen, none",
                other
            ),
        }
    }
}

/// Configuration for the emojis step.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EmojiConfig {
    pub replace_task_emojis: Option<bool>,
    pub remove_other_emojis: Option<bool>,
    pub file_extensions: Option<Vec<String>>,
    pub recursive: Option<bool>,
}

/// Configuration for the todo step.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TodoConfig {
    pub default_priority: Option<String>,
    pub file_names: Option<Vec<String>>,
    pub recursive: Option<bool>,
}

impl TodoConfig {
    /// Builds the TODO formatter options this config describes.
    pub fn to_options(&self, dry_run: bool) -> TodoOptions {
        let mut options = TodoOptions {
            dry_run,
            ..Default::default()
        };
        if let Some(ref v) = self.default_priority {
            options.default_priority = v.clone();
        }
        if let Some(ref v) = self.file_names {
            options.file_names = v.clone();
        }
        if let Some(v) = self.recursive {
            options.recursive = v;
        }
        options
    }
}

/// Configuration for the ascii step.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AsciiConfig {
    pub file_extensions: Option<Vec<String>>,
    pub recursive: Option<bool>,
}

impl AsciiConfig {
    /// Builds the ASCII normalizer options this config describes.
    pub fn to_options(&self, dry_run: bool) -> AsciiOptions {
        let mut options = AsciiOptions {
            dry_run,
            ..Default::default()
        };
        if let Some(ref v) = self.file_extensions {
            options.file_extensions = v.clone();
        }
        if let Some(v) = self.recursive {
            options.recursive = v;
        }
        options
    }
}

/// Configuration for the clean step.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CleanConfig {
    pub remove_trailing: Option<bool>,
    pub insert_final_newline: Option<bool>,
    pub trim_trailing_blank_lines: Option<bool>,
    pub strip_bom: Option<bool>,
    pub file_extensions: Option<Vec<String>>,
    pub recursive: Option<bool>,
}

/// Configuration for the convert step.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConvertConfig {
    pub from_format: Option<String>,
    pub to_format: Option<String>,
    pub file_extensions: Option<Vec<String>>,
    pub recursive: Option<bool>,
    pub prefix: Option<String>,
    pub suffix: Option<String>,
    pub glob: Option<String>,
    pub word_filter: Option<String>,
    pub strip_prefix: Option<String>,
    pub strip_suffix: Option<String>,
    pub replace_prefix_from: Option<String>,
    pub replace_prefix_to: Option<String>,
    pub replace_suffix_from: Option<String>,
    pub replace_suffix_to: Option<String>,
}

/// Configuration for the group step.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GroupConfig {
    pub separator: Option<String>,
    pub min_count: Option<usize>,
    pub strip_prefix: Option<bool>,
    pub from_suffix: Option<bool>,
    pub recursive: Option<bool>,
}

/// Configuration for the endings step.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EndingsConfig {
    pub style: Option<String>,
    pub file_extensions: Option<Vec<String>>,
    pub recursive: Option<bool>,
}

/// Configuration for the indent step.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IndentConfig {
    pub style: Option<String>,
    pub width: Option<usize>,
    pub file_extensions: Option<Vec<String>>,
    pub recursive: Option<bool>,
}

/// A single replace pattern in config.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReplacePatternEntry {
    pub find: String,
    pub replace: String,
    /// Match `find` as plain text and insert `replace` without `$` expansion.
    #[serde(default)]
    pub literal: bool,
    /// Match regardless of case.
    #[serde(default)]
    pub ignore_case: bool,
    /// Match whole words only: `getUser` does not match inside `getUserName`.
    #[serde(default)]
    pub word: bool,
}

impl ReplacePatternEntry {
    /// The regex pattern this entry describes, with `literal` and
    /// `ignore_case` folded into `find` and `replace`.
    pub fn to_pattern(&self) -> ReplacePattern {
        let (mut find, replace) = if self.literal {
            (regex::escape(&self.find), self.replace.replace('$', "$$"))
        } else {
            (self.find.clone(), self.replace.clone())
        };
        if self.word {
            find = if self.literal {
                // `\b` beside a non-word character would demand a word
                // character next to it, so `$x` could never match.
                let is_word = |c: Option<char>| c.is_some_and(|c| c.is_alphanumeric() || c == '_');
                let start = if is_word(self.find.chars().next()) {
                    r"\b"
                } else {
                    ""
                };
                let end = if is_word(self.find.chars().next_back()) {
                    r"\b"
                } else {
                    ""
                };
                format!("{}{}{}", start, find, end)
            } else {
                format!(r"\b(?:{})\b", find)
            };
        }
        if self.ignore_case {
            find = format!("(?i){}", find);
        }
        ReplacePattern { find, replace }
    }
}

/// Configuration for the replace step.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReplaceConfig {
    pub patterns: Option<Vec<ReplacePatternEntry>>,
    pub file_extensions: Option<Vec<String>>,
    pub recursive: Option<bool>,
}

/// Configuration for the header step.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HeaderConfig {
    pub text: Option<String>,
    pub update_year: Option<bool>,
    /// `text` is the body only; each file gets it in its comment syntax.
    pub comment: Option<bool>,
    /// A regex: a leading comment block that matches it is replaced.
    pub replace_existing: Option<String>,
    pub file_extensions: Option<Vec<String>>,
    pub recursive: Option<bool>,
}

/// Configuration for the editorconfig step.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EditorConfigConfig {
    /// Also rewrite indentation from `indent_style` and `tab_width`.
    pub indent: Option<bool>,
    pub recursive: Option<bool>,
}

/// Converts a two-element `[from, to]` config entry into a pair.
fn pair(values: &Option<Vec<String>>, field: &str) -> crate::Result<Option<(String, String)>> {
    match values {
        None => Ok(None),
        Some(v) if v.len() == 2 => Ok(Some((v[0].clone(), v[1].clone()))),
        Some(v) => anyhow::bail!("{} expects exactly 2 values, got {}", field, v.len()),
    }
}

impl RenameConfig {
    /// Builds the renamer options this config describes.
    ///
    /// This is the single place option assembly happens. The CLI builds a
    /// `RenameConfig` from its flags and calls this, and so does the preset
    /// runner -- previously each had its own copy, and they drifted.
    pub fn to_options(&self, dry_run: bool) -> crate::Result<RenameOptions> {
        let mut options = RenameOptions {
            dry_run,
            ..Default::default()
        };
        if let Some(v) = self.parse_case_transform()? {
            options.case_transform = v;
        }
        if let Some(v) = self.parse_space_replace()? {
            options.space_replace = v;
        }
        if let Some(v) = self.recursive {
            options.recursive = v;
        }
        if let Some(v) = self.include_symlinks {
            options.include_symlinks = v;
        }
        options.add_prefix = self.add_prefix.clone();
        options.remove_prefix = self.remove_prefix.clone();
        options.add_suffix = self.add_suffix.clone();
        options.remove_suffix = self.remove_suffix.clone();
        options.replace_prefix = pair(&self.replace_prefix, "rename.replace_prefix")?;
        options.regex = pair(&self.regex, "rename.regex")?
            .map(|(find, replace)| RenameOptions::compile_regex(&find, &replace))
            .transpose()?;
        options.dirs = self.dirs.unwrap_or(false);
        options.replace_suffix = pair(&self.replace_suffix, "rename.replace_suffix")?;
        options.timestamp_format = match self.timestamp.as_deref() {
            None => TimestampFormat::None,
            Some("long") => TimestampFormat::Long,
            Some("short") => TimestampFormat::Short,
            Some("none") => TimestampFormat::None,
            Some(other) => anyhow::bail!(
                "unknown rename.timestamp '{}'. Valid values: long, short, none",
                other
            ),
        };
        Ok(options)
    }
}

impl EmojiConfig {
    /// Builds the emoji transformer options this config describes.
    pub fn to_options(&self, dry_run: bool) -> EmojiOptions {
        let mut options = EmojiOptions {
            dry_run,
            ..Default::default()
        };
        if let Some(v) = self.replace_task_emojis {
            options.replace_task_emojis = v;
        }
        if let Some(v) = self.remove_other_emojis {
            options.remove_other_emojis = v;
        }
        if let Some(ref v) = self.file_extensions {
            options.file_extensions = v.clone();
        }
        if let Some(v) = self.recursive {
            options.recursive = v;
        }
        options
    }
}

impl CleanConfig {
    /// Builds the whitespace cleaner options this config describes.
    pub fn to_options(&self, dry_run: bool) -> WhitespaceOptions {
        let mut options = WhitespaceOptions {
            dry_run,
            ..Default::default()
        };
        if let Some(v) = self.remove_trailing {
            options.remove_trailing = v;
        }
        if let Some(v) = self.insert_final_newline {
            options.insert_final_newline = v;
        }
        if let Some(v) = self.trim_trailing_blank_lines {
            options.trim_trailing_blank_lines = v;
        }
        if let Some(v) = self.strip_bom {
            options.strip_bom = v;
        }
        if let Some(ref v) = self.file_extensions {
            options.file_extensions = v.clone();
        }
        if let Some(v) = self.recursive {
            options.recursive = v;
        }
        options
    }
}

impl ConvertConfig {
    pub fn parse_from_format(&self) -> Option<CaseFormat> {
        self.from_format.as_deref().and_then(parse_case_format)
    }

    pub fn parse_to_format(&self) -> Option<CaseFormat> {
        self.to_format.as_deref().and_then(parse_case_format)
    }

    /// Builds the case converter options this config describes.
    pub fn to_options(&self, dry_run: bool) -> crate::Result<ConvertOptions> {
        let from = self
            .parse_from_format()
            .ok_or_else(|| anyhow::anyhow!("convert.from_format is missing or invalid"))?;
        let to = self
            .parse_to_format()
            .ok_or_else(|| anyhow::anyhow!("convert.to_format is missing or invalid"))?;

        let defaults = ConvertOptions::new(from, to);
        Ok(ConvertOptions {
            file_extensions: self
                .file_extensions
                .clone()
                .unwrap_or(defaults.file_extensions.clone()),
            recursive: self.recursive.unwrap_or(true),
            dry_run,
            prefix: self.prefix.clone().unwrap_or_default(),
            suffix: self.suffix.clone().unwrap_or_default(),
            strip_prefix: self.strip_prefix.clone(),
            strip_suffix: self.strip_suffix.clone(),
            replace_prefix: both(
                &self.replace_prefix_from,
                &self.replace_prefix_to,
                "convert.replace_prefix",
            )?,
            replace_suffix: both(
                &self.replace_suffix_from,
                &self.replace_suffix_to,
                "convert.replace_suffix",
            )?,
            glob: self.glob.clone(),
            word_filter: self.word_filter.clone(),
            ..defaults
        })
    }

    /// Builds the case converter this config describes.
    pub fn to_converter(&self, dry_run: bool) -> crate::Result<CaseConverter> {
        CaseConverter::new(self.to_options(dry_run)?)
    }
}

/// Pairs `{field}_from` and `{field}_to`, which must be given together.
fn both(
    from: &Option<String>,
    to: &Option<String>,
    field: &str,
) -> crate::Result<Option<(String, String)>> {
    match (from, to) {
        (None, None) => Ok(None),
        (Some(f), Some(t)) => Ok(Some((f.clone(), t.clone()))),
        _ => anyhow::bail!("{}_from and {}_to must be given together", field, field),
    }
}

impl GroupConfig {
    /// Builds the file grouper options this config describes.
    pub fn to_options(&self, dry_run: bool) -> crate::Result<GroupOptions> {
        let mut options = GroupOptions {
            dry_run,
            ..Default::default()
        };
        if let Some(ref v) = self.separator {
            let mut chars = v.chars();
            match (chars.next(), chars.next()) {
                (Some(c), None) => options.separator = c,
                _ => anyhow::bail!("group.separator must be a single character, got '{}'", v),
            }
        }
        if let Some(v) = self.min_count {
            options.min_count = v;
        }
        if let Some(v) = self.strip_prefix {
            options.strip_prefix = v;
        }
        if let Some(v) = self.from_suffix {
            options.from_suffix = v;
            // Splitting at the last separator only makes sense together with
            // stripping the prefix that precedes it.
            if v {
                options.strip_prefix = true;
            }
        }
        if let Some(v) = self.recursive {
            options.recursive = v;
        }
        Ok(options)
    }
}

impl EndingsConfig {
    /// Builds the line ending normalizer options this config describes.
    pub fn to_options(&self, dry_run: bool) -> crate::Result<EndingsOptions> {
        let mut options = EndingsOptions {
            dry_run,
            ..Default::default()
        };
        if let Some(ref v) = self.style {
            options.style = LineEnding::parse(v).ok_or_else(|| {
                anyhow::anyhow!("unknown endings.style '{}'. Valid values: lf, crlf, cr", v)
            })?;
        }
        if let Some(ref v) = self.file_extensions {
            options.file_extensions = v.clone();
        }
        if let Some(v) = self.recursive {
            options.recursive = v;
        }
        Ok(options)
    }
}

impl IndentConfig {
    /// Builds the indentation normalizer options this config describes.
    pub fn to_options(&self, dry_run: bool) -> crate::Result<IndentOptions> {
        let mut options = IndentOptions {
            dry_run,
            ..Default::default()
        };
        if let Some(ref v) = self.style {
            options.style = IndentStyle::parse(v).ok_or_else(|| {
                anyhow::anyhow!("unknown indent.style '{}'. Valid values: spaces, tabs", v)
            })?;
        }
        if let Some(v) = self.width {
            if v == 0 {
                anyhow::bail!("indent.width must be greater than 0");
            }
            options.width = v;
        }
        if let Some(ref v) = self.file_extensions {
            options.file_extensions = v.clone();
        }
        if let Some(v) = self.recursive {
            options.recursive = v;
        }
        Ok(options)
    }
}

impl ReplaceConfig {
    /// Builds the content replacer options this config describes.
    pub fn to_options(&self, dry_run: bool) -> crate::Result<ReplaceOptions> {
        let patterns = self
            .patterns
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("replace.patterns is missing"))?
            .iter()
            .map(ReplacePatternEntry::to_pattern)
            .collect();

        let mut options = ReplaceOptions {
            patterns,
            dry_run,
            ..Default::default()
        };
        if let Some(ref v) = self.file_extensions {
            options.file_extensions = v.clone();
        }
        if let Some(v) = self.recursive {
            options.recursive = v;
        }
        Ok(options)
    }
}

impl HeaderConfig {
    /// Builds the header manager options this config describes.
    pub fn to_options(&self, dry_run: bool) -> crate::Result<HeaderOptions> {
        let text = self
            .text
            .clone()
            .ok_or_else(|| anyhow::anyhow!("header.text is missing"))?;

        let mut options = HeaderOptions {
            text,
            dry_run,
            ..Default::default()
        };
        if let Some(v) = self.update_year {
            options.update_year = v;
        }
        if let Some(v) = self.comment {
            options.comment = v;
            // Comment mode selects by comment syntax unless told otherwise.
            if v {
                options.file_extensions.clear();
            }
        }
        options.replace_existing = self.replace_existing.clone();
        if let Some(ref v) = self.file_extensions {
            options.file_extensions = v.clone();
        }
        if let Some(v) = self.recursive {
            options.recursive = v;
        }
        Ok(options)
    }
}

fn parse_case_format(s: &str) -> Option<CaseFormat> {
    match s {
        "camel" | "camelCase" => Some(CaseFormat::CamelCase),
        "pascal" | "PascalCase" => Some(CaseFormat::PascalCase),
        "snake" | "snake_case" => Some(CaseFormat::SnakeCase),
        "screaming_snake" | "SCREAMING_SNAKE_CASE" => Some(CaseFormat::ScreamingSnakeCase),
        "kebab" | "kebab-case" => Some(CaseFormat::KebabCase),
        "screaming_kebab" | "SCREAMING-KEBAB-CASE" => Some(CaseFormat::ScreamingKebabCase),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_deserialize_full_config() {
        let json = r#"{
            "code": {
                "steps": ["rename", "emojis", "clean"],
                "rename": {
                    "case_transform": "lowercase",
                    "space_replace": "hyphen",
                    "recursive": true,
                    "include_symlinks": false
                },
                "emojis": {
                    "replace_task_emojis": true,
                    "remove_other_emojis": false,
                    "file_extensions": [".md", ".txt"]
                },
                "clean": {
                    "remove_trailing": true,
                    "file_extensions": [".rs", ".py"]
                }
            },
            "templates": {
                "steps": ["group", "clean"],
                "group": {
                    "separator": "_",
                    "min_count": 3,
                    "strip_prefix": true,
                    "from_suffix": false
                }
            }
        }"#;

        let config: ReformatConfig = serde_json::from_str(json).unwrap();
        assert_eq!(config.len(), 2);

        let code = &config["code"];
        assert_eq!(code.steps, vec!["rename", "emojis", "clean"]);

        let rename = code.rename.as_ref().unwrap();
        assert_eq!(rename.case_transform.as_deref(), Some("lowercase"));
        assert_eq!(
            rename.parse_case_transform().unwrap(),
            Some(CaseTransform::Lowercase)
        );
        assert_eq!(
            rename.parse_space_replace().unwrap(),
            Some(SpaceReplace::Hyphen)
        );

        let emojis = code.emojis.as_ref().unwrap();
        assert_eq!(emojis.replace_task_emojis, Some(true));
        assert_eq!(emojis.remove_other_emojis, Some(false));
        assert_eq!(
            emojis.file_extensions.as_ref().unwrap(),
            &vec![".md".to_string(), ".txt".to_string()]
        );

        let templates = &config["templates"];
        assert_eq!(templates.steps, vec!["group", "clean"]);
        let group = templates.group.as_ref().unwrap();
        assert_eq!(group.min_count, Some(3));
        assert_eq!(group.strip_prefix, Some(true));
    }

    #[test]
    fn test_deserialize_minimal_config() {
        let json = r#"{
            "quick": {
                "steps": ["clean"]
            }
        }"#;

        let config: ReformatConfig = serde_json::from_str(json).unwrap();
        let quick = &config["quick"];
        assert_eq!(quick.steps, vec!["clean"]);
        assert!(quick.rename.is_none());
        assert!(quick.emojis.is_none());
        assert!(quick.clean.is_none());
        assert!(quick.convert.is_none());
        assert!(quick.group.is_none());
    }

    #[test]
    fn test_deserialize_convert_config() {
        let json = r#"{
            "case-fix": {
                "steps": ["convert"],
                "convert": {
                    "from_format": "camel",
                    "to_format": "snake",
                    "file_extensions": [".py"],
                    "recursive": true,
                    "prefix": "pre_",
                    "suffix": "_suf"
                }
            }
        }"#;

        let config: ReformatConfig = serde_json::from_str(json).unwrap();
        let preset = &config["case-fix"];
        let convert = preset.convert.as_ref().unwrap();
        assert_eq!(convert.parse_from_format(), Some(CaseFormat::CamelCase));
        assert_eq!(convert.parse_to_format(), Some(CaseFormat::SnakeCase));
        assert_eq!(convert.prefix.as_deref(), Some("pre_"));
        assert_eq!(convert.suffix.as_deref(), Some("_suf"));
    }

    #[test]
    fn test_replace_prefix_halves_must_be_paired() {
        let json = r#"{"p": {"steps": ["convert"], "convert": {
            "from_format": "camel", "to_format": "snake", "replace_prefix_from": "I"}}}"#;
        let config: ReformatConfig = serde_json::from_str(json).unwrap();
        let err = config["p"]
            .convert
            .as_ref()
            .unwrap()
            .to_options(false)
            .unwrap_err()
            .to_string();
        assert!(err.contains("replace_prefix_to"), "got: {}", err);
    }

    #[test]
    fn test_literal_and_ignore_case_patterns() {
        let entry = |find: &str, replace: &str, literal, ignore_case| ReplacePatternEntry {
            find: find.to_string(),
            replace: replace.to_string(),
            literal,
            ignore_case,
            word: false,
        };
        let apply = |e: ReplacePatternEntry, text: &str| {
            let p = e.to_pattern();
            regex::Regex::new(&p.find)
                .unwrap()
                .replace_all(text, p.replace.as_str())
                .into_owned()
        };

        assert_eq!(
            apply(entry("a.b(", "$1 x", true, false), "a.b( axb("),
            "$1 x axb("
        );
        assert_eq!(
            apply(entry("todo", "DONE", false, true), "TODO todo"),
            "DONE DONE"
        );
        assert_eq!(apply(entry("f(", "g(", true, true), "F(1)"), "g(1)");

        let word = |find: &str, literal| ReplacePatternEntry {
            word: true,
            ..entry(find, "X", literal, false)
        };
        let text = "getUser getUserName $getUser _getUser";
        assert_eq!(
            apply(word("getUser", true), text),
            "X getUserName $X _getUser"
        );
        assert_eq!(
            apply(word("$getUser", true), text),
            "getUser getUserName X _getUser"
        );
        assert_eq!(
            apply(word("get(User|Id)", false), text),
            "X getUserName $X _getUser"
        );
    }

    #[test]
    fn test_unknown_enum_value_is_rejected() {
        let json = r#"{"p": {"steps": ["rename"], "rename": {"case_transform": "lowercse"}}}"#;
        let config: ReformatConfig = serde_json::from_str(json).unwrap();
        let err = config["p"]
            .rename
            .as_ref()
            .unwrap()
            .parse_case_transform()
            .unwrap_err()
            .to_string();
        assert!(err.contains("lowercse"), "got: {}", err);
        assert!(err.contains("Valid values"), "got: {}", err);
    }

    #[test]
    fn test_validate_steps_valid() {
        let steps = vec![
            "rename".to_string(),
            "emojis".to_string(),
            "clean".to_string(),
        ];
        assert!(validate_steps("test", &steps).is_ok());
    }

    #[test]
    fn test_validate_steps_invalid() {
        let steps = vec!["rename".to_string(), "bogus".to_string()];
        let err = validate_steps("test", &steps).unwrap_err();
        assert!(err.to_string().contains("unknown step 'bogus'"));
    }

    #[test]
    fn test_parse_case_format() {
        assert_eq!(parse_case_format("camel"), Some(CaseFormat::CamelCase));
        assert_eq!(parse_case_format("camelCase"), Some(CaseFormat::CamelCase));
        assert_eq!(parse_case_format("pascal"), Some(CaseFormat::PascalCase));
        assert_eq!(parse_case_format("snake"), Some(CaseFormat::SnakeCase));
        assert_eq!(
            parse_case_format("screaming_snake"),
            Some(CaseFormat::ScreamingSnakeCase)
        );
        assert_eq!(parse_case_format("kebab"), Some(CaseFormat::KebabCase));
        assert_eq!(
            parse_case_format("screaming_kebab"),
            Some(CaseFormat::ScreamingKebabCase)
        );
        assert_eq!(parse_case_format("unknown"), None);
    }

    /// A misspelled key must be reported, not silently dropped: the user
    /// believes they configured something that never took effect.
    #[test]
    fn test_unknown_fields_are_rejected() {
        let json = r#"{
            "test": {
                "steps": ["clean"],
                "clean": {
                    "remove_trailing": true,
                    "some_future_field": 42
                }
            }
        }"#;

        let result: Result<ReformatConfig, _> = serde_json::from_str(json);
        let err = result.unwrap_err().to_string();
        assert!(
            err.contains("some_future_field"),
            "the unknown key should be named in the error, got: {}",
            err
        );
    }

    #[test]
    fn test_only_one_group_step_is_allowed() {
        let steps = vec!["group".to_string(), "group".to_string()];
        assert!(validate_steps("p", &steps).is_err());
    }

    fn preset(json: &str) -> Preset {
        serde_json::from_str(json).unwrap()
    }

    #[test]
    fn test_inline_steps_carry_their_own_config() {
        let p = preset(
            r##"{"steps": [
                {"use": "header", "text": "// A", "file_extensions": [".rs"]},
                {"use": "header", "text": "# A", "file_extensions": [".py"]},
                "clean"
            ]}"##,
        );
        assert_eq!(p.steps, vec!["header", "header", "clean"]);
        let specs = p.resolve("p").unwrap();
        let texts: Vec<_> = specs
            .iter()
            .filter_map(|s| match s {
                StepSpec::Header(c) => c.text.clone(),
                _ => None,
            })
            .collect();
        assert_eq!(texts, ["// A", "# A"]);
    }

    #[test]
    fn test_inline_step_errors_name_the_problem() {
        let err = |json: &str| {
            serde_json::from_str::<Preset>(json)
                .unwrap_err()
                .to_string()
        };
        assert!(err(r#"{"steps": [{"text": "x"}]}"#).contains("\"use\""));
        assert!(err(r#"{"steps": [{"use": "bogus"}]}"#).contains("unknown step 'bogus'"));
        let unknown = err(r#"{"steps": [{"use": "clean", "typo": 1}]}"#);
        assert!(unknown.contains("typo"), "got: {}", unknown);
        assert!(err(r#"{"steps": [3]}"#).contains("a step is a name"));
    }

    #[test]
    fn test_preset_defaults_fill_only_unset_fields() {
        let p = preset(
            r#"{"steps": ["clean", "endings", "todo", {"use": "indent", "recursive": true}],
                "file_extensions": [".rs"], "recursive": false,
                "endings": {"file_extensions": [".bat"]}}"#,
        );
        let specs = p.resolve("p").unwrap();
        let StepSpec::Clean(clean) = &specs[0] else {
            panic!()
        };
        assert_eq!(
            clean.file_extensions.as_deref(),
            Some(&[".rs".to_string()][..])
        );
        let StepSpec::Endings(endings) = &specs[1] else {
            panic!()
        };
        assert_eq!(
            endings.file_extensions.as_deref(),
            Some(&[".bat".to_string()][..])
        );
        let StepSpec::Todo(todo) = &specs[2] else {
            panic!()
        };
        assert!(todo.file_names.is_none(), "todo selects by name");
        assert!(!specs[0].recursive());
        assert!(specs[3].recursive(), "the step's own setting wins");
    }

    #[test]
    fn test_widen_for_include_keeps_explicit_extensions() {
        let p = preset(
            r#"{"steps": ["clean", "header"], "header": {"text": "x", "file_extensions": [".rs"]}}"#,
        );
        let mut specs = p.resolve("p").unwrap();
        specs.iter_mut().for_each(StepSpec::widen_for_include);
        let StepSpec::Clean(clean) = &specs[0] else {
            panic!()
        };
        assert_eq!(clean.file_extensions.as_deref(), Some(&[][..]));
        let StepSpec::Header(header) = &specs[1] else {
            panic!()
        };
        assert_eq!(
            header.file_extensions.as_deref(),
            Some(&[".rs".to_string()][..])
        );
    }
}
