//! A provider's request for more information about an order or a holder, and the answer it gets back
//! (`REQ-CAT-25`; 7.0.0).
//!
//! - **The schemas.** A provider declares, in its advertisement's declarations, each JSON Schema it may ask with
//!   ([`InformationSchema`]): an id, a version, what it is about (an order or a holder) and the schema itself. A schema
//!   is a provider's, so it isn't trusted: it must be in a closed subset of JSON Schema ([`check_information_schema`],
//!   `urn:rutent:provider-role:information-schema`), with no `$ref` of any kind, no recursion, at most
//!   [`INFORMATION_SCHEMA_MAX_DEPTH`] levels of objects, at most [`INFORMATION_SCHEMA_MAX_BYTES`] bytes of canonical
//!   JSON, and patterns of at most [`INFORMATION_SCHEMA_PATTERN_MAX`] characters that a linear-time matcher runs. Its
//!   `title`, `description`s and options are plain text, with no link and no markup; it never asks for card data, a
//!   password, a one-time code or a key ([`REFUSED_FIELD_WORDS`], [`REFUSED_FIELD_PHRASES`]); and its `required` names
//!   only properties it has. One id and version names one schema for good: a later advertisement that changes it under
//!   the same version is refused ([`RuleViolation::InformationSchemaChangedUnderItsVersion`](super::RuleViolation)).
//!   The operator accepts each id and version before any request with it is shown to anyone
//!   ([`check_information_request`]'s `accepted`).
//! - **The request** ([`InformationRequest`], shape `urn:rutent:provider-role:information-request`) is the provider's
//!   signed statement, sent of its own accord: the request's id, what it is about, the schema by id and version, and
//!   until when it holds. The version is fixed when the request is made.
//! - **The answer** ([`InformationAnswer`]) is the operator's operation to the provider, carrying the document the
//!   holder (or the operator acting for them, recorded so) gave, which must validate against that schema at that
//!   version ([`check_information_answer`] holds the rest). The document goes only to the provider: Core never logs
//!   it, and keeps only a digest keyed per request (`REQ-CAT-25`). The answer is a claim the provider weighs, never
//!   value.

use alloc::{collections::BTreeSet, string::String, vec::Vec};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::canonical::to_canonical;
use super::envelope::{Statement, StatementShape};
use super::operation::Operation;
use super::outcome::{NoDetail, Refused};
use super::types::SafeInteger;
use super::validate::{RuleViolation, made_after, not_before, seconds_between, well_formed_time};

/// The `shape` of a provider's request for information.
pub const INFORMATION_REQUEST_SHAPE: &str = "urn:rutent:provider-role:information-request";

/// The most schemas one advertisement declares: 8. A provider asks a few things, not a catalogue of forms.
pub const INFORMATION_SCHEMAS_MAX: usize = 8;

/// The most bytes a declared schema's canonical JSON (RFC 8785) holds: 8 KiB, room for 32 described fields.
pub const INFORMATION_SCHEMA_MAX_BYTES: usize = 8192;

/// The most levels of objects a declared schema nests, the root counted: 3.
pub const INFORMATION_SCHEMA_MAX_DEPTH: usize = 3;

/// The most characters a declared schema's `pattern` holds: 128. Core evaluates patterns with a linear-time matcher,
/// and a short pattern keeps even that cheap.
pub const INFORMATION_SCHEMA_PATTERN_MAX: usize = 128;

/// The words a declared schema's property names may not contain, each as a whole word of the name: card data,
/// passwords, one-time codes and keys, which a holder never gives a provider through rutent. A name is split into
/// words at every character that isn't a letter or digit and at each lower-to-upper case change, then lower-cased.
/// The list is closed; the operator's acceptance of each schema ([`check_information_request`]) catches the rest.
pub const REFUSED_FIELD_WORDS: [&str; 24] = [
    "password",
    "passwd",
    "passcode",
    "passphrase",
    "pin",
    "pan",
    "cvv",
    "cvv2",
    "cvc",
    "cvc2",
    "otp",
    "totp",
    "hotp",
    "2fa",
    "mfa",
    "secret",
    "mnemonic",
    "seed",
    "token",
    "apikey",
    "privkey",
    "clave",
    "contrasena",
    "contraseña",
];

/// The phrases a declared schema's property names may not contain anywhere, once lower-cased with every character
/// that isn't a letter or digit taken out: what [`REFUSED_FIELD_WORDS`] can't catch as one word. A password, passcode,
/// PIN code, CVV or secret is refused inside a longer name too (`passwords`, `userpassword`, `pin_code`, `cardcvv`,
/// `clientsecret`), while ordinary names (`shipping_address`, `postcode`) pass.
pub const REFUSED_FIELD_PHRASES: [&str; 25] = [
    "password",
    "passwd",
    "passcode",
    "passphrase",
    "pincode",
    "cardpin",
    "cvv",
    "secret",
    "cardnumber",
    "cardno",
    "creditcard",
    "debitcard",
    "securitycode",
    "cardverification",
    "onetimecode",
    "onetimepassword",
    "verificationcode",
    "privatekey",
    "secretkey",
    "apikey",
    "accesstoken",
    "seedphrase",
    "recoveryphrase",
    "numerodetarjeta",
    "codigodeseguridad",
];

/// The most properties one object of a declared schema lists: 32.
pub const INFORMATION_SCHEMA_PROPERTIES_MAX: usize = 32;

/// The longest string a declared schema's `maxLength` may allow: 1024 characters.
pub const INFORMATION_SCHEMA_STRING_MAX: u64 = 1024;

/// The most bytes an answer's document holds, as canonical JSON: 16 KiB.
pub const INFORMATION_ANSWER_MAX_BYTES: usize = 16_384;

/// The longest a request for information holds: 72 hours from when it was made. A person has to answer, often over a
/// weekend; a request still needed later is asked again under a new id.
pub const INFORMATION_REQUEST_MAX_SECONDS: i64 = 72 * 3_600;

/// One JSON Schema a provider may ask with, as its advertisement declares it. Schema:
/// `urn:rutent:provider-role:information-schema#/$defs/entry`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InformationSchema {
    /// The schema's id, the provider's.
    pub id: String,
    /// Its version, from 1. One id and version is one schema for good.
    pub version: SafeInteger,
    /// What a request with it is about.
    pub about: InformationAbout,
    /// The schema itself, in the closed subset [`check_information_schema`] holds.
    pub schema: Value,
}

/// What a request for information is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InformationAbout {
    /// One order.
    Order,
    /// One holder, by the subject reference the provider knows them under (`REQ-CPL-10`).
    Holder,
}

/// A schema named by its id and version.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SchemaRef {
    /// The schema's id.
    pub id: String,
    /// Its version.
    pub version: SafeInteger,
}

/// A schema's id and version bound to its content (7.0.0): what the operator accepted for a provider, or what Core saw a
/// provider declare. `digest` is the lowercase hex SHA-256 of [`information_schema_content`], computed by Core from the
/// declaration it holds, never taken from the provider. Schema:
/// `urn:rutent:provider-role:information-request#/$defs/schema_digest`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SchemaDigest {
    /// The schema's id.
    pub id: String,
    /// Its version.
    pub version: SafeInteger,
    /// The lowercase hex SHA-256 of its content.
    pub digest: String,
}

/// The defined form a schema's digest is taken over (`REQ-CAT-25`; 7.0.0): the RFC 8785 canonical JSON of the whole
/// declared entry, `{"about", "id", "schema", "version"}`, as the advertisement states it. So a change to any field,
/// text, option, bound or kind under one id and version changes the digest. `None` if it has no canonical form.
pub fn information_schema_content(entry: &InformationSchema) -> Option<Vec<u8>> {
    to_canonical(entry).ok()
}

/// What a request is about, by `kind`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Subject {
    /// An order.
    Order(OrderSubject),
    /// A holder.
    Holder(HolderSubject),
}

impl Subject {
    /// Which of the two it is.
    pub fn about(&self) -> InformationAbout {
        match self {
            Self::Order(_) => InformationAbout::Order,
            Self::Holder(_) => InformationAbout::Holder,
        }
    }
}

/// An order a request is about.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OrderSubject {
    /// The order.
    pub order: String,
}

/// A holder a request is about.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HolderSubject {
    /// The holder's subject reference at this provider (`REQ-CPL-10`).
    pub holder: String,
}

/// A provider's request for information (7.0.0): the body of a statement of shape [`INFORMATION_REQUEST_SHAPE`], made
/// by the provider. It carries no document of its own: what is asked is the schema it names. Schema:
/// `urn:rutent:provider-role:information-request#/$defs/request`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InformationRequest {
    /// The request's own id, the provider's.
    pub request: String,
    /// The provider asking: the statement's maker.
    pub provider: String,
    /// What it is about.
    pub about: Subject,
    /// The schema the answer must validate against, at the version fixed now.
    pub schema: SchemaRef,
    /// Until when it holds: at most [`INFORMATION_REQUEST_MAX_SECONDS`] after it was made.
    pub expires_at: String,
}

impl StatementShape for InformationRequest {
    const SHAPE: &'static str = INFORMATION_REQUEST_SHAPE;
}

/// The operator's operation that hands a provider the answer to its request (7.0.0). Never a dry run. The document
/// goes to the provider alone; Core keeps none of it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InformationAnswer {
    /// This operation's transaction: its result names it.
    pub transaction: String,
    /// The provider that asked.
    pub provider: String,
    /// The request's id.
    pub request: String,
    /// What the request was about.
    pub about: Subject,
    /// The schema the document validates against: the request's, at the request's version.
    pub schema: SchemaRef,
    /// Who gave it (`REQ-AUZ-9`).
    pub answered_by: AnsweredBy,
    /// The document: at most [`INFORMATION_ANSWER_MAX_BYTES`] bytes of canonical JSON, valid against the schema.
    pub answer: Value,
}

/// Who gave an answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AnsweredBy {
    /// The holder, or their delegate, in their session.
    Holder,
    /// The operator, acting for them, recorded as such.
    Operator,
}

/// A provider's result for an information answer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InformationAnswerResult {
    /// The transaction this answers.
    pub transaction: String,
    /// Received, or refused.
    pub outcome: InformationAnswerOutcome,
}

/// An information answer's outcome, by `status`. Neither moves anything: received says only that the provider holds it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum InformationAnswerOutcome {
    /// The provider holds the answer. It says nothing of what it decides on it.
    Received(NoDetail),
    /// The provider refused it, with its class.
    Refused(Refused),
}

/// How a declared schema leaves the closed subset.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InformationSchemaViolation {
    /// Its canonical JSON is longer than [`INFORMATION_SCHEMA_MAX_BYTES`], or it has no canonical form.
    TooLarge,
    /// Objects nest deeper than [`INFORMATION_SCHEMA_MAX_DEPTH`].
    TooDeep,
    /// The root isn't a closed object (`type` `object`, `additionalProperties` `false`).
    NotAClosedObjectAtTheRoot,
    /// A keyword outside the subset, `$ref`, `$id`, `$defs` and every other reference among them, at the path.
    ForbiddenKeyword {
        /// Where, as a JSON pointer.
        at: String,
    },
    /// A field is no string, integer, boolean, enumeration or closed object of the subset, at the path.
    NotAFieldOfTheSubset {
        /// Where.
        at: String,
    },
    /// A `pattern` is longer than [`INFORMATION_SCHEMA_PATTERN_MAX`], at the path.
    PatternTooLong {
        /// Where.
        at: String,
    },
    /// A string field has no `maxLength`, or one above [`INFORMATION_SCHEMA_STRING_MAX`], at the path.
    UnboundedString {
        /// Where.
        at: String,
    },
    /// An object lists more than [`INFORMATION_SCHEMA_PROPERTIES_MAX`] properties, at the path.
    TooManyProperties {
        /// Where.
        at: String,
    },
    /// A `title`, a `description` or an enumeration's option isn't plain text: it holds a link (`//`, `www.`, a URI
    /// scheme such as `mailto:`, `tel:` or `data:`, a bare host name, or a numeric address followed by a path or a
    /// port), markup (`<`, `>`, `](`), a control character, or a format or default-ignorable character of Unicode
    /// 16.0.0, at the path. It is shown to a person as plain text only.
    TextNotPlain {
        /// Where.
        at: String,
    },
    /// A property asks for card data, a password, a one-time code or a key, by its name ([`REFUSED_FIELD_WORDS`],
    /// [`REFUSED_FIELD_PHRASES`]), at the path.
    SensitiveField {
        /// Where.
        at: String,
    },
    /// A `pattern` uses what a linear-time matcher doesn't run: a backreference, a lookaround, an atomic group, a
    /// conditional, a recursion or subroutine call, or a possessive quantifier, at the path. Every pattern must also
    /// compile in that matcher at publishing.
    PatternNotLinearTime {
        /// Where.
        at: String,
    },
    /// `required` names a property the object doesn't have, at the path.
    RequiredNotAProperty {
        /// Where.
        at: String,
    },
}

/// Holds a declared schema to the closed subset: a closed object at the root, whose properties are strings (with a
/// `maxLength`, and optionally a `minLength` and a short `pattern` a linear-time matcher runs), integers (optionally
/// bounded), booleans, enumerations of strings, or closed objects of the same, at most [`INFORMATION_SCHEMA_MAX_DEPTH`]
/// deep; `required` naming only properties the object has; `title`, `description` and options, as plain text;
/// no property asking for card data, a password, a one-time code or a key; nothing else. The schema
/// `urn:rutent:provider-role:information-schema` states the shape, but not the size, the text, the names, the
/// patterns' syntax or `required`'s names.
pub fn check_information_schema(entry: &InformationSchema) -> Vec<InformationSchemaViolation> {
    let mut out = Vec::new();
    if to_canonical(&entry.schema).map_or(true, |bytes| bytes.len() > INFORMATION_SCHEMA_MAX_BYTES)
    {
        out.push(InformationSchemaViolation::TooLarge);
    }
    match &entry.schema {
        Value::Object(root)
            if root.get("type") == Some(&Value::from("object"))
                && root.get("additionalProperties") == Some(&Value::Bool(false)) =>
        {
            object(root, "", 1, true, &mut out);
        }
        _ => out.push(InformationSchemaViolation::NotAClosedObjectAtTheRoot),
    }
    out
}

fn object(
    node: &serde_json::Map<String, Value>,
    at: &str,
    depth: usize,
    root: bool,
    out: &mut Vec<InformationSchemaViolation>,
) {
    if depth > INFORMATION_SCHEMA_MAX_DEPTH {
        out.push(InformationSchemaViolation::TooDeep);
        return;
    }
    let allowed: &[&str] = if root {
        &[
            "type",
            "additionalProperties",
            "properties",
            "required",
            "title",
            "description",
        ]
    } else {
        &[
            "type",
            "additionalProperties",
            "properties",
            "required",
            "description",
        ]
    };
    forbid(node, allowed, at, out);
    plain(node, "title", at, out);
    plain(node, "description", at, out);
    if let Some(Value::Array(required)) = node.get("required") {
        let properties = node.get("properties").and_then(Value::as_object);
        for (index, name) in required.iter().enumerate() {
            if !name
                .as_str()
                .is_some_and(|name| properties.is_some_and(|p| p.contains_key(name)))
            {
                out.push(InformationSchemaViolation::RequiredNotAProperty {
                    at: alloc::format!("{at}/required/{index}"),
                });
            }
        }
    }
    if let Some(Value::Object(properties)) = node.get("properties") {
        if properties.len() > INFORMATION_SCHEMA_PROPERTIES_MAX {
            out.push(InformationSchemaViolation::TooManyProperties { at: at.into() });
        }
        for (name, field) in properties {
            let here = alloc::format!("{at}/properties/{name}");
            if sensitive(name) {
                out.push(InformationSchemaViolation::SensitiveField { at: here.clone() });
            }
            let Value::Object(field) = field else {
                out.push(InformationSchemaViolation::NotAFieldOfTheSubset { at: here });
                continue;
            };
            if field.get("type").and_then(Value::as_str) != Some("object") {
                plain(field, "description", &here, out);
            }
            match field.get("type").and_then(Value::as_str) {
                Some("object")
                    if field.get("additionalProperties") == Some(&Value::Bool(false)) =>
                {
                    object(field, &here, depth + 1, false, out);
                }
                Some("string") => {
                    forbid(
                        field,
                        &["type", "maxLength", "minLength", "pattern", "description"],
                        &here,
                        out,
                    );
                    if field
                        .get("maxLength")
                        .and_then(Value::as_u64)
                        .is_none_or(|n| n == 0 || n > INFORMATION_SCHEMA_STRING_MAX)
                    {
                        out.push(InformationSchemaViolation::UnboundedString { at: here.clone() });
                    }
                    if let Some(pattern) = field.get("pattern").and_then(Value::as_str) {
                        if pattern.chars().count() > INFORMATION_SCHEMA_PATTERN_MAX {
                            out.push(InformationSchemaViolation::PatternTooLong {
                                at: here.clone(),
                            });
                        }
                        if !linear_time(pattern) {
                            out.push(InformationSchemaViolation::PatternNotLinearTime { at: here });
                        }
                    }
                }
                Some("integer") => forbid(
                    field,
                    &["type", "minimum", "maximum", "description"],
                    &here,
                    out,
                ),
                Some("boolean") => forbid(field, &["type", "description"], &here, out),
                None if field.contains_key("enum") => {
                    forbid(field, &["enum", "description"], &here, out);
                    if let Some(Value::Array(options)) = field.get("enum") {
                        for (index, option) in options.iter().enumerate() {
                            if option.as_str().is_some_and(|text| !plain_text(text)) {
                                out.push(InformationSchemaViolation::TextNotPlain {
                                    at: alloc::format!("{here}/enum/{index}"),
                                });
                            }
                        }
                    }
                }
                _ => out.push(InformationSchemaViolation::NotAFieldOfTheSubset { at: here }),
            }
        }
    }
}

/// Pushes [`InformationSchemaViolation::TextNotPlain`] where `node`'s `key` is a string that isn't plain text.
fn plain(
    node: &serde_json::Map<String, Value>,
    key: &str,
    at: &str,
    out: &mut Vec<InformationSchemaViolation>,
) {
    let Some(text) = node.get(key).and_then(Value::as_str) else {
        return;
    };
    if !plain_text(text) {
        out.push(InformationSchemaViolation::TextNotPlain {
            at: alloc::format!("{at}/{key}"),
        });
    }
}

/// The characters a description, title or other shown text never holds, as `(first, last)` ranges: every code point
/// of general category `Cf` (format) in **Unicode 16.0.0**, and every `Default_Ignorable_Code_Point` of that version
/// (the variation selectors, U+034F, the Hangul fillers and the unassigned ones included). Each is invisible, or shown
/// in a way the reader can't rely on, so it can split a host's name past the bare-host rule (`pay.e`, U+FE0F,
/// `xample`). The table is written out because the crate takes no Unicode data dependency; it is checked against
/// that version's `UnicodeData.txt`, `PropList.txt` and `DerivedCoreProperties.txt`, and each range has its own test.
/// Control characters (`Cc`) are refused apart, by `char::is_control`.
const HIDDEN_CHARACTERS: [(char, char); 25] = [
    ('\u{00ad}', '\u{00ad}'),   // SOFT HYPHEN (Cf)
    ('\u{034f}', '\u{034f}'),   // COMBINING GRAPHEME JOINER (default-ignorable, Mn)
    ('\u{0600}', '\u{0605}'),   // ARABIC NUMBER SIGN .. ARABIC NUMBER MARK ABOVE (Cf)
    ('\u{061c}', '\u{061c}'),   // ARABIC LETTER MARK (Cf)
    ('\u{06dd}', '\u{06dd}'),   // ARABIC END OF AYAH (Cf)
    ('\u{070f}', '\u{070f}'),   // SYRIAC ABBREVIATION MARK (Cf)
    ('\u{0890}', '\u{0891}'),   // ARABIC POUND MARK ABOVE .. ARABIC PIASTRE MARK ABOVE (Cf)
    ('\u{08e2}', '\u{08e2}'),   // ARABIC DISPUTED END OF AYAH (Cf)
    ('\u{115f}', '\u{1160}'), // HANGUL CHOSEONG FILLER, HANGUL JUNGSEONG FILLER (default-ignorable, Lo)
    ('\u{17b4}', '\u{17b5}'), // KHMER VOWEL INHERENT AQ, AA (default-ignorable, Mn)
    ('\u{180b}', '\u{180f}'), // MONGOLIAN FREE VARIATION SELECTORS and VOWEL SEPARATOR (Cf, Mn)
    ('\u{200b}', '\u{200f}'), // ZERO WIDTH SPACE .. RIGHT-TO-LEFT MARK (Cf)
    ('\u{202a}', '\u{202e}'), // LEFT-TO-RIGHT EMBEDDING .. RIGHT-TO-LEFT OVERRIDE (Cf)
    ('\u{2060}', '\u{206f}'), // WORD JOINER .. NOMINAL DIGIT SHAPES, U+2065 unassigned (Cf, default-ignorable)
    ('\u{3164}', '\u{3164}'), // HANGUL FILLER (default-ignorable, Lo)
    ('\u{fe00}', '\u{fe0f}'), // VARIATION SELECTOR-1 .. VARIATION SELECTOR-16 (default-ignorable, Mn)
    ('\u{feff}', '\u{feff}'), // ZERO WIDTH NO-BREAK SPACE (Cf)
    ('\u{ffa0}', '\u{ffa0}'), // HALFWIDTH HANGUL FILLER (default-ignorable, Lo)
    ('\u{fff0}', '\u{fffb}'), // unassigned U+FFF0..U+FFF8 (default-ignorable), INTERLINEAR ANNOTATION marks (Cf)
    ('\u{110bd}', '\u{110bd}'), // KAITHI NUMBER SIGN (Cf)
    ('\u{110cd}', '\u{110cd}'), // KAITHI NUMBER SIGN ABOVE (Cf)
    ('\u{13430}', '\u{1343f}'), // EGYPTIAN HIEROGLYPH format controls (Cf)
    ('\u{1bca0}', '\u{1bca3}'), // SHORTHAND FORMAT LETTER OVERLAP .. SHORTHAND FORMAT UP STEP (Cf)
    ('\u{1d173}', '\u{1d17a}'), // MUSICAL SYMBOL BEGIN BEAM .. END PHRASE (Cf)
    ('\u{e0000}', '\u{e0fff}'), // tags, VARIATION SELECTOR-17..256, the unassigned rest (Cf, Mn, default-ignorable)
];

/// The full stops a browser reads as a host's dot (UTS #46 maps each to `.`): `.`, the ideographic full stop U+3002,
/// the fullwidth full stop U+FF0E and the halfwidth ideographic full stop U+FF61. All four join a numeric address's
/// groups; only [`name_dot`]s make a host's name.
fn host_dot(c: char) -> bool {
    matches!(c, '.' | '\u{3002}' | '\u{ff0e}' | '\u{ff61}')
}

/// The dots that make a host's name: `.` and the fullwidth full stop U+FF0E. U+3002 and U+FF61 end every sentence in
/// Chinese and Japanese text, so they don't (a known limit: `pay。example` passes).
fn name_dot(c: char) -> bool {
    matches!(c, '.' | '\u{ff0e}')
}

/// The abbreviations a whole word may be, with its ASCII punctuation around it taken off, though they have a host's
/// shape: a closed list, never a shape. `Bs.As` isn't on it, since `.as` is an ending: write it in full.
const HOST_SHAPED_ABBREVIATIONS: [&str; 3] = ["EE.UU", "p.ej", "P.ej"];

/// Whether `text` is plain text a person can be shown: no control character, none of [`HIDDEN_CHARACTERS`], no
/// markup, and no link: no `//`, `www.`, URI scheme a viewer follows (`mailto:`, `javascript:`, `tel:`, `data:`,
/// `sms:`, `file:`), bare host name such as `pay.example`, `pay.example/x` or `pay。example`, or numeric address
/// followed by a path or a port (`10.0.0.1/x`, `1.2.3.4:80`). See [`names_a_host`] for what counts as a host, and
/// what doesn't.
fn plain_text(text: &str) -> bool {
    let lower = text.to_lowercase();
    let hidden = |c: char| {
        c.is_control()
            || matches!(c, '<' | '>')
            || HIDDEN_CHARACTERS
                .iter()
                .any(|&(first, last)| (first..=last).contains(&c))
    };
    let scheme = |token: &str| {
        let token = token.trim_start_matches(|c: char| !c.is_alphanumeric());
        ["mailto:", "javascript:", "tel:", "data:", "sms:", "file:"]
            .iter()
            .any(|s| token.starts_with(s))
    };
    !(text.chars().any(hidden)
        || ["//", "www.", "]("].iter().any(|mark| lower.contains(mark))
        || lower.contains("javascript:")
        || lower.split_whitespace().any(scheme)
        // The text as written, so the abbreviations' list matches its case exactly.
        || text.split_whitespace().any(names_a_host))
}

/// Whether `token` names a host. Two forms count:
///
/// - a [`name_dot`] after a letter or digit, followed by two letters of any script, so `pay.example`, `t.co` and
///   `pay.пример` are hosts, unless the whole word is one of [`HOST_SHAPED_ABBREVIATIONS`];
/// - a numeric IPv4 address, four groups of one to three digits (ASCII or fullwidth) joined by any [`host_dot`],
///   followed by a path (`/`) or a port (`:` and a digit), and starting at a boundary: not right after an ASCII
///   letter or digit, a fullwidth digit, or a dot that follows a digit. A Chinese or Japanese character before it is
///   a boundary, so `请访问10.0.0.1/x` is a host.
///
/// The general combining marks ([`general_combining_mark`]) are skipped first, so `cafe` + U+0301 + `.com` is a host.
///
/// What it doesn't catch, so as not to refuse ordinary text: a name after U+3002 or U+FF61 (`pay。example`), and a
/// numeric address with no path or port (`10.0.0.1` reads as a version number). What it doesn't model is in the
/// contract's README. It goes by shape and isn't complete, so shown text is never made a link.
fn names_a_host(token: &str) -> bool {
    let bare = token.trim_matches(|c: char| c.is_ascii_punctuation());
    if HOST_SHAPED_ABBREVIATIONS.contains(&bare) {
        return false;
    }
    let t: Vec<char> = token
        .chars()
        .filter(|&c| !general_combining_mark(c))
        .collect();
    let ending = |i: usize| {
        t.get(i + 1).is_some_and(|c| c.is_alphabetic())
            && t.get(i + 2).is_some_and(|c| c.is_alphabetic())
    };
    (1..t.len()).any(|i| name_dot(t[i]) && t[i - 1].is_alphanumeric() && ending(i))
        || numeric_address(&t)
}

/// The marks of the general combining blocks: Combining Diacritical Marks (U+0300 to U+036F), their Extended
/// (U+1AB0 to U+1AFF) and Supplement (U+1DC0 to U+1DFF) blocks, the marks for symbols (U+20D0 to U+20FF) and the
/// half marks (U+FE20 to U+FE2F). An address parser folds an accent into the letter before it, so each is skipped
/// when [`names_a_host`] reads a token.
fn general_combining_mark(c: char) -> bool {
    matches!(
        c,
        '\u{0300}'..='\u{036f}'
            | '\u{1ab0}'..='\u{1aff}'
            | '\u{1dc0}'..='\u{1dff}'
            | '\u{20d0}'..='\u{20ff}'
            | '\u{fe20}'..='\u{fe2f}'
    )
}

/// An ASCII digit, or a fullwidth one (U+FF10 to U+FF19), which an address parser reads as ASCII.
fn address_digit(c: &char) -> bool {
    c.is_ascii_digit() || ('\u{ff10}'..='\u{ff19}').contains(c)
}

/// Whether `t` holds a numeric IPv4 address followed by a path or a port ([`names_a_host`]).
fn numeric_address(t: &[char]) -> bool {
    (0..t.len()).any(|start| {
        let digit = |i: usize| t.get(i).is_some_and(address_digit);
        if start > 0
            && (t[start - 1].is_ascii_alphanumeric()
                || digit(start - 1)
                || (host_dot(t[start - 1]) && start > 1 && digit(start - 2)))
        {
            return false;
        }
        let mut i = start;
        for group in 0..4 {
            if group > 0 {
                if !t.get(i).is_some_and(|&c| host_dot(c)) {
                    return false;
                }
                i += 1;
            }
            let digits = t[i..].iter().take_while(|c| address_digit(c)).count();
            if !(1..=3).contains(&digits) {
                return false;
            }
            i += digits;
        }
        match t.get(i) {
            Some('/') => true,
            Some(':') => t.get(i + 1).is_some_and(address_digit),
            _ => false,
        }
    })
}

/// Whether a property's name asks for card data, a password, a one-time code or a key.
fn sensitive(name: &str) -> bool {
    let mut words: Vec<String> = Vec::new();
    let mut word = String::new();
    let mut previous_lower = false;
    for c in name.chars() {
        if !c.is_alphanumeric() {
            if !word.is_empty() {
                words.push(core::mem::take(&mut word));
            }
            previous_lower = false;
            continue;
        }
        if c.is_uppercase() && previous_lower && !word.is_empty() {
            words.push(core::mem::take(&mut word));
        }
        previous_lower = c.is_lowercase() || c.is_ascii_digit();
        word.extend(c.to_lowercase());
    }
    if !word.is_empty() {
        words.push(word);
    }
    let joined: String = words.concat();
    words
        .iter()
        .any(|w| REFUSED_FIELD_WORDS.contains(&w.as_str()))
        || REFUSED_FIELD_PHRASES
            .iter()
            .any(|phrase| joined.contains(phrase))
}

/// Whether a pattern uses only what a linear-time matcher runs: no backreference (`\1` to `\9`, `\k`, `\g`), no
/// lookaround (`(?=`, `(?!`, `(?<=`, `(?<!`), no atomic group (`(?>`), no conditional (`(?(`), no recursion or
/// subroutine call (`(?R)`, `(?1)`, `(?+1)`, `(?-1)`, `(?&n)`, `(?P>n)`, `(?P=n)`) and no possessive quantifier (`*+`,
/// `++`, `?+`, `}+`). It reads escapes and character classes, so `\(?=` and `[(?=]` are literal. It is a syntactic
/// bar, not a parser: that the pattern compiles in that matcher is the publishing platform's to check as well, and
/// that compile refuses what this list leaves out.
fn linear_time(pattern: &str) -> bool {
    let chars: Vec<char> = pattern.chars().collect();
    let mut i = 0;
    let mut in_class = false;
    let mut after_quantifier = false;
    while i < chars.len() {
        let c = chars[i];
        if c == '\\' {
            match chars.get(i + 1) {
                None => return false,
                Some(d) if !in_class && (('1'..='9').contains(d) || matches!(d, 'k' | 'g')) => {
                    return false;
                }
                Some(_) => {}
            }
            i += 2;
            after_quantifier = false;
            continue;
        }
        if in_class {
            if c == ']' {
                in_class = false;
            }
            i += 1;
            continue;
        }
        match c {
            '[' => {
                in_class = true;
                i += 1;
                if chars.get(i) == Some(&'^') {
                    i += 1;
                }
                if chars.get(i) == Some(&']') {
                    i += 1;
                }
                after_quantifier = false;
                continue;
            }
            '(' if chars.get(i + 1) == Some(&'?') => {
                match (chars.get(i + 2), chars.get(i + 3)) {
                    // Lookaround and atomic groups.
                    (Some('=' | '!' | '>'), _) | (Some('<'), Some('=' | '!')) => return false,
                    // Conditionals, recursion and subroutine calls: `(?(`, `(?R)`, `(?&n)`, `(?P>n)`, `(?P=n)`,
                    // `(?1)`, `(?+1)`, `(?-1)`.
                    (Some('(' | 'R' | '&'), _) | (Some('P'), Some('>' | '=')) => return false,
                    (Some(d), _) if d.is_ascii_digit() => return false,
                    (Some('+' | '-'), Some(d)) if d.is_ascii_digit() => return false,
                    _ => {}
                }
                after_quantifier = false;
            }
            '+' if after_quantifier => return false,
            '*' | '+' | '?' | '}' => {
                after_quantifier = true;
                i += 1;
                continue;
            }
            _ => after_quantifier = false,
        }
        i += 1;
    }
    true
}

fn forbid(
    node: &serde_json::Map<String, Value>,
    allowed: &[&str],
    at: &str,
    out: &mut Vec<InformationSchemaViolation>,
) {
    for keyword in node.keys() {
        if !allowed.contains(&keyword.as_str()) {
            out.push(InformationSchemaViolation::ForbiddenKeyword {
                at: alloc::format!("{at}/{keyword}"),
            });
        }
    }
}

/// Whether one list declares an id and version twice: the index of each repeat and of its first.
pub(crate) fn repeated_schemas(schemas: &[InformationSchema]) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    for (i, entry) in schemas.iter().enumerate() {
        if let Some(first) = schemas[..i]
            .iter()
            .position(|e| e.id == entry.id && e.version == entry.version)
        {
            out.push((i, first));
        }
    }
    out
}

/// The ids and versions of `previous` that `next` declares with another schema or subject.
pub(crate) fn changed_under_their_version(
    previous: &[InformationSchema],
    next: &[InformationSchema],
) -> Vec<usize> {
    let mut seen = BTreeSet::new();
    next.iter()
        .enumerate()
        .filter(|(_, n)| {
            previous.iter().any(|p| {
                p.id == n.id
                    && p.version == n.version
                    && (p.schema != n.schema || p.about != n.about)
            })
        })
        .filter(|(_, n)| seen.insert((n.id.clone(), n.version.get())))
        .map(|(i, _)| i)
        .collect()
}

/// How a request for information, or an answer to one, breaks its rules.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InformationMismatch {
    /// The request's maker isn't the provider it names.
    OfAnotherProvider,
    /// The request names a schema id and version its provider doesn't declare.
    SchemaNotDeclared,
    /// The request names a schema id and version the operator hasn't accepted: no request with it is shown to anyone.
    SchemaNotAccepted,
    /// The operator accepted that id and version with other content than its provider now declares under it: for
    /// example a schema dropped from an advertisement and declared again with other fields. No request with it is
    /// shown to anyone.
    AcceptedUnderOtherContent,
    /// The request is about another kind of subject than its schema.
    AboutAnotherKind,
    /// `expires_at` is no time in the schema's form, or is before the request was made.
    ExpiresBeforeMade,
    /// The request holds longer than [`INFORMATION_REQUEST_MAX_SECONDS`].
    ExpiresBeyondItsBound,
    /// The operation isn't an information answer.
    NotAnInformationAnswer,
    /// The answer names another request.
    AnswersAnotherRequest,
    /// The answer goes to another provider than the one that asked.
    ToAnotherProvider,
    /// The answer names another schema id or version than the request fixed.
    AnotherSchemaVersion,
    /// The answer is about another subject than the request.
    AboutAnotherSubject,
    /// The answer was made after the request expired.
    AnsweredAfterExpiry,
    /// The answer's document is longer than [`INFORMATION_ANSWER_MAX_BYTES`] as canonical JSON.
    AnswerTooLarge,
}

/// Holds a provider's request to its rules: its own, naming a schema its provider declares (`declared`, from the
/// advertisement Core holds) and the operator has accepted for that provider (`accepted`, from Core's settings), with
/// the content it accepted: the digest Core computes now, with `sha256_hex`, of the declared entry's
/// [`information_schema_content`] must be the accepted one, whatever the advertisements in between said. It is about
/// the same kind of subject, and expires after it was made and within [`INFORMATION_REQUEST_MAX_SECONDS`].
/// `sha256_hex` is Core's SHA-256, giving lowercase hex; the contract defines what it is taken over.
pub fn check_information_request(
    request: &Statement<InformationRequest>,
    declared: &[InformationSchema],
    accepted: &[SchemaDigest],
    sha256_hex: &dyn Fn(&[u8]) -> String,
) -> Result<(), Vec<InformationMismatch>> {
    let mut out = Vec::new();
    let held = &request.statement;
    if request.maker != held.provider {
        out.push(InformationMismatch::OfAnotherProvider);
    }
    match declared
        .iter()
        .find(|e| e.id == held.schema.id && e.version == held.schema.version)
    {
        None => out.push(InformationMismatch::SchemaNotDeclared),
        Some(entry) if entry.about != held.about.about() => {
            out.push(InformationMismatch::AboutAnotherKind);
        }
        Some(entry) => match accepted
            .iter()
            .find(|a| a.id == held.schema.id && a.version == held.schema.version)
        {
            None => out.push(InformationMismatch::SchemaNotAccepted),
            Some(a) => {
                if !information_schema_content(entry)
                    .is_some_and(|bytes| sha256_hex(&bytes).eq_ignore_ascii_case(&a.digest))
                {
                    out.push(InformationMismatch::AcceptedUnderOtherContent);
                }
            }
        },
    }
    if !well_formed_time(&held.expires_at) || !made_after(&held.expires_at, &request.made_at) {
        out.push(InformationMismatch::ExpiresBeforeMade);
    } else if seconds_between(&request.made_at, &held.expires_at)
        .is_none_or(|s| s > INFORMATION_REQUEST_MAX_SECONDS)
    {
        out.push(InformationMismatch::ExpiresBeyondItsBound);
    }
    if out.is_empty() { Ok(()) } else { Err(out) }
}

/// Holds a provider's declared schemas to every id and version Core ever saw it declare (`REQ-CAT-25`; 7.0.0): one id
/// and version is one content for good, so one that reappears with other content is refused, even after an
/// advertisement that dropped it (`InformationSchemaChangedUnderItsVersion`, by its index in `declared`). `seen` is
/// Core's history: the digest of every id and version the provider declared in any advertisement Core admitted, kept
/// for good: never dropped when an advertisement drops the schema, nor when the provider leaves and is admitted again,
/// which is no clean slate. [`validate_successor`]
/// compares only two advertisements in a row; this compares with that history.
///
/// [`validate_successor`]: super::validate_successor
pub fn check_information_schemas_against_history(
    seen: &[SchemaDigest],
    declared: &[InformationSchema],
    sha256_hex: &dyn Fn(&[u8]) -> String,
) -> Result<(), Vec<RuleViolation>> {
    let out: Vec<RuleViolation> = declared
        .iter()
        .enumerate()
        .filter(|(_, entry)| {
            seen.iter()
                .filter(|held| held.id == entry.id && held.version == entry.version)
                .any(|held| {
                    !information_schema_content(entry)
                        .is_some_and(|bytes| sha256_hex(&bytes).eq_ignore_ascii_case(&held.digest))
                })
        })
        .map(|(schema, _)| RuleViolation::InformationSchemaChangedUnderItsVersion { schema })
        .collect();
    if out.is_empty() { Ok(()) } else { Err(out) }
}

/// One information request id restated (7.0.0).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InformationRestated {
    /// One provider stated one request id twice with other content, another key or another deployment: a request is
    /// bound to its id, as pauses and pay-in instructions are, and a change is a new request under a new id.
    RestatedUnderOneId,
}

/// Holds two requests of one provider under one id to one request (`REQ-CAT-25`; 7.0.0): the same statement, key and
/// deployment, so a repeat is a repeat and anything else is refused. Requests of other providers or ids pass. The
/// first one Core held, with its `made_at`, is the request; a repeat moves nothing.
pub fn check_one_information_request(
    earlier: &Statement<InformationRequest>,
    later: &Statement<InformationRequest>,
) -> Result<(), InformationRestated> {
    let (a, b) = (&earlier.statement, &later.statement);
    if earlier.maker != later.maker || a.provider != b.provider || a.request != b.request {
        return Ok(());
    }
    if a != b
        || earlier.signature.key != later.signature.key
        || earlier.deployment != later.deployment
    {
        return Err(InformationRestated::RestatedUnderOneId);
    }
    Ok(())
}

/// Holds an answer to the request it answers: to the provider that asked, naming the request, its subject and its
/// schema at the version fixed by the request, made while the request held, and no larger than
/// [`INFORMATION_ANSWER_MAX_BYTES`]. That the document validates against the schema is the reader's JSON Schema
/// validator's, outside this pure check.
pub fn check_information_answer(
    request: &Statement<InformationRequest>,
    answer: &Statement<Operation>,
) -> Result<(), Vec<InformationMismatch>> {
    let Operation::InformationAnswer(given) = &answer.statement else {
        return Err(alloc::vec![InformationMismatch::NotAnInformationAnswer]);
    };
    let asked = &request.statement;
    let mut out = Vec::new();
    if given.request != asked.request {
        out.push(InformationMismatch::AnswersAnotherRequest);
    }
    if given.provider != asked.provider || given.provider != request.maker {
        out.push(InformationMismatch::ToAnotherProvider);
    }
    if given.schema != asked.schema {
        out.push(InformationMismatch::AnotherSchemaVersion);
    }
    if given.about != asked.about {
        out.push(InformationMismatch::AboutAnotherSubject);
    }
    if !not_before(&asked.expires_at, &answer.made_at) {
        out.push(InformationMismatch::AnsweredAfterExpiry);
    }
    if to_canonical(&given.answer).map_or(true, |bytes| bytes.len() > INFORMATION_ANSWER_MAX_BYTES)
    {
        out.push(InformationMismatch::AnswerTooLarge);
    }
    if out.is_empty() { Ok(()) } else { Err(out) }
}
