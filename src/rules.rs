//! What `adr` refuses before it makes any upstream call (plan S6, "Fields").
//!
//! Every rule here is one `adr-db` also holds, as a backstop. `adr` states it
//! first so a malformed request costs no `-db` round trip, and so a request
//! that `-db` would refuse never reaches the store. The bounds are `adr-db`'s,
//! field for field: `adr` and `adr-db` must agree on every record at the 1 MiB
//! bound (ADR-1636), so the sum below is the one `adr-db`'s `validate::bound`
//! takes, and it counts the values as `adr` SENDS them (the trimmed title, the
//! stored `subsystem`).
//!
//! `adr` makes no membership check and reads no `Scope` field but its presence:
//! the gateway's check and `adr-db`'s project axis carry ADR-1650.

use tonic::Status;

use crate::pb::yadgar::adr::v1::AdrStatus;
use crate::pb::yadgar::adrapi::v1::{adr_ref, AdrFields, AdrRef};
use crate::pb::yadgar::common::v1::{Idempotency, Scope, Visibility};

/// The width of `adr_write.idem_key`, in bytes.
pub const MAX_KEY_BYTES: usize = 255; // ADR-0569-EXCEPTION(CB): the claim column's width, not a knob.
/// The record bound: the caller-written text, summed in UTF-8 bytes (ADR-1636).
pub const MAX_TEXT_BYTES: usize = 1024 * 1024; // ADR-0569-EXCEPTION(CB): ruled by ADR-1636, not a knob.
/// `title` is 1 to 256 code points after trim.
pub const MAX_TITLE_CHARS: usize = 256; // ADR-0569-EXCEPTION(CB): the column's width, not a knob.
/// One `legacy_supersedes` entry, in bytes.
pub const MAX_LEGACY_BYTES: usize = 255; // ADR-0569-EXCEPTION(CB): a contract bound, not a knob.
/// `subsystem` is `[a-z0-9._-]{1,64}` once trimmed and lowercased.
pub const MAX_SUBSYSTEM_CHARS: usize = 64; // ADR-0569-EXCEPTION(CB): a contract bound, not a knob.
/// `supersedes` entries, at most: `adr-db`'s bound, the record bound divided by
/// the 47 bytes of one `yadgar:adr:<uuid>` id.
pub const MAX_SUPERSEDES: usize = MAX_TEXT_BYTES / 47; // ADR-0569-EXCEPTION(CB): derived from the record bound, not a knob.

/// The paths an `EditAdr` mask may name, relative to `AdrFields`.
pub const MASKABLE: [&str; 11] = [
    "title",
    "decided_on",
    "context",
    "decision",
    "rationale",
    "alternatives_rejected",
    "consequences",
    "revisit_trigger",
    "subsystem",
    "supersedes",
    "legacy_supersedes",
];

fn invalid(message: impl Into<String>) -> Status {
    Status::invalid_argument(message.into())
}

/// Every `AdrService` RPC carries the attested `Scope`.
pub fn scope(scope: &Option<Scope>) -> Result<(), Status> {
    match scope {
        Some(_) => Ok(()),
        None => Err(invalid("scope is required and is attested by the gateway")),
    }
}

/// A write names its key: present, and at most [`MAX_KEY_BYTES`] bytes.
pub fn idempotency(idempotency: &Option<Idempotency>) -> Result<(), Status> {
    let key = idempotency.as_ref().map_or("", |i| i.key.as_str());
    if key.is_empty() {
        return Err(invalid("a write needs an idempotency key"));
    }
    if key.len() > MAX_KEY_BYTES {
        return Err(invalid(format!(
            "the idempotency key is {} bytes; at most {MAX_KEY_BYTES} are allowed",
            key.len()
        )));
    }
    Ok(())
}

/// A record named by exactly one of `id` and `number`.
pub fn adr_ref(adr: &Option<AdrRef>) -> Result<&adr_ref::Key, Status> {
    adr.as_ref()
        .and_then(|r| r.key.as_ref())
        .ok_or_else(|| invalid("exactly one of adr.id and adr.number is required"))
}

/// The create status: PROPOSED or ACCEPTED, nothing else.
pub fn create_status(status: i32) -> Result<AdrStatus, Status> {
    match AdrStatus::try_from(status) {
        Ok(s @ (AdrStatus::Proposed | AdrStatus::Accepted)) => Ok(s),
        _ => Err(invalid(format!(
            "fields.status {status} may not be created: PROPOSED or ACCEPTED only"
        ))),
    }
}

/// The level the caller sets on a create (AO15): unset, PRIVATE or PROJECT.
/// Returns what to send in `meta.visibility`, which is 0 when the caller set
/// nothing. TEAM, ORG and a number outside the enum are refused.
pub fn create_visibility(requested: i32) -> Result<i32, Status> {
    match Visibility::try_from(requested) {
        Ok(Visibility::Unspecified | Visibility::Private | Visibility::Project) => Ok(requested),
        _ => Err(invalid(format!(
            "fields.visibility {requested} may not be set: PRIVATE or PROJECT only (AO15)"
        ))),
    }
}

/// An edit mask, resolved to the paths it names. `status` and `visibility` are
/// refused with their own reasons; an empty mask and an unknown path are
/// refused too.
pub fn mask_paths(paths: &[String]) -> Result<Vec<&str>, Status> {
    if paths.is_empty() {
        return Err(invalid("update_mask must name at least one field"));
    }
    let mut named = Vec::with_capacity(paths.len());
    for path in paths {
        match path.as_str() {
            "status" => {
                return Err(invalid(
                    "update_mask names status: a status moves only through TransitionAdr",
                ))
            }
            "visibility" => {
                return Err(invalid(
                    "update_mask names visibility: visibility is fixed at create (AO15)",
                ))
            }
            p => match MASKABLE.iter().find(|m| **m == p) {
                Some(m) => named.push(*m),
                None => {
                    return Err(invalid(format!(
                        "update_mask names an unknown field: {p:?}"
                    )))
                }
            },
        }
    }
    Ok(named)
}

/// The fields as `adr` will send them: the title trimmed and the subsystem as
/// stored. The other text goes unchanged.
pub struct Checked {
    pub title: String,
    pub subsystem: String,
}

/// Whether the check covers `field`: every field on a create (`mask` is
/// `None`), the named ones on an edit.
fn covers(mask: Option<&[&str]>, field: &str) -> bool {
    mask.is_none_or(|paths| paths.contains(&field))
}

/// Check the caller-written fields: all of them for a create, the named ones
/// for an edit. Nothing is refused for a field the mask leaves out.
pub fn check_fields(f: &AdrFields, mask: Option<&[&str]>) -> Result<Checked, Status> {
    let title = f.title.trim().to_string();
    if covers(mask, "title") && (title.is_empty() || title.chars().count() > MAX_TITLE_CHARS) {
        return Err(invalid(format!(
            "fields.title must be 1 to {MAX_TITLE_CHARS} code points after trim"
        )));
    }
    if covers(mask, "decided_on") && !real_date(&f.decided_on) {
        return Err(invalid(format!(
            "fields.decided_on {:?} is not a calendar date as YYYY-MM-DD",
            echo(&f.decided_on)
        )));
    }
    let prose = [
        ("context", &f.context),
        ("decision", &f.decision),
        ("rationale", &f.rationale),
        ("consequences", &f.consequences),
        ("revisit_trigger", &f.revisit_trigger),
    ];
    if let Some((field, _)) = prose
        .iter()
        .find(|(name, v)| covers(mask, name) && v.trim().is_empty())
    {
        return Err(invalid(format!("fields.{field} is required and not blank")));
    }
    entries(f, mask)?;
    let subsystem = if covers(mask, "subsystem") {
        subsystem(&f.subsystem)?
    } else {
        String::new()
    };
    let checked = Checked { title, subsystem };
    bound(f, mask, &checked)?;
    Ok(checked)
}

/// `subsystem`, trimmed and lowercased, and `[a-z0-9._-]{0,64}`: it is
/// optional, so a blank value stays blank (as `adr-db` stores it).
fn subsystem(raw: &str) -> Result<String, Status> {
    let stored = raw.trim().to_lowercase();
    let shaped = stored.chars().count() <= MAX_SUBSYSTEM_CHARS
        && stored.bytes().all(|b| {
            b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'.' | b'_' | b'-')
        });
    if shaped {
        return Ok(stored);
    }
    Err(invalid(format!(
        "fields.subsystem {:?} must match [a-z0-9._-]{{1,{MAX_SUBSYSTEM_CHARS}}} once trimmed \
         and lowercased",
        echo(raw)
    )))
}

/// The list fields: no blank entry, a legacy reference of at most
/// [`MAX_LEGACY_BYTES`] bytes, and at most [`MAX_SUPERSEDES`] targets.
fn entries(f: &AdrFields, mask: Option<&[&str]>) -> Result<(), Status> {
    if covers(mask, "alternatives_rejected")
        && f.alternatives_rejected.iter().any(|a| a.trim().is_empty())
    {
        return Err(invalid("fields.alternatives_rejected holds a blank entry"));
    }
    if covers(mask, "legacy_supersedes")
        && f.legacy_supersedes
            .iter()
            .any(|l| l.trim().is_empty() || l.len() > MAX_LEGACY_BYTES)
    {
        return Err(invalid(format!(
            "fields.legacy_supersedes entries are non-blank and at most {MAX_LEGACY_BYTES} bytes"
        )));
    }
    if covers(mask, "supersedes") && f.supersedes.iter().any(|r| r.key.is_none()) {
        return Err(invalid(
            "fields.supersedes holds a reference with neither id nor number set",
        ));
    }
    if covers(mask, "supersedes") && f.supersedes.len() > MAX_SUPERSEDES {
        return Err(invalid(format!(
            "fields.supersedes holds {} entries; at most {MAX_SUPERSEDES} are allowed",
            f.supersedes.len()
        )));
    }
    Ok(())
}

/// The 1 MiB record bound (ADR-1636) over the covered fields, as `adr-db`'s
/// `validate::bound` sums them: the title, `decided_on`, the five prose
/// fields, `subsystem`, every `alternatives_rejected` entry and every
/// `legacy_supersedes` entry, in UTF-8 bytes.
fn bound(f: &AdrFields, mask: Option<&[&str]>, checked: &Checked) -> Result<(), Status> {
    let scalar = |name: &str, value: &str| if covers(mask, name) { value.len() } else { 0 };
    let list = |name: &str, values: &[String]| {
        if covers(mask, name) {
            values.iter().map(String::len).sum::<usize>()
        } else {
            0
        }
    };
    let total = scalar("title", &checked.title)
        + scalar("decided_on", &f.decided_on)
        + scalar("context", &f.context)
        + scalar("decision", &f.decision)
        + scalar("rationale", &f.rationale)
        + scalar("consequences", &f.consequences)
        + scalar("revisit_trigger", &f.revisit_trigger)
        + scalar("subsystem", &checked.subsystem)
        + list("alternatives_rejected", &f.alternatives_rejected)
        + list("legacy_supersedes", &f.legacy_supersedes);
    if total > MAX_TEXT_BYTES {
        return Err(invalid(format!(
            "the record's text is {total} bytes; at most {MAX_TEXT_BYTES} are allowed (ADR-1636)"
        )));
    }
    Ok(())
}

/// At most 64 bytes of a caller's value for a refusal text, cut on a character
/// boundary, so a multi-MiB field cannot fill the `grpc-message` trailer.
fn echo(value: &str) -> String {
    const MAX_ECHO_BYTES: usize = 64; // ADR-0569-EXCEPTION(CB): a message bound, not a knob.
    if value.len() <= MAX_ECHO_BYTES {
        return value.to_string();
    }
    let mut end = MAX_ECHO_BYTES;
    while !value.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}...", &value[..end])
}

/// `YYYY-MM-DD`, and a day the calendar has.
pub fn real_date(s: &str) -> bool {
    let b = s.as_bytes();
    let digits = |r: std::ops::Range<usize>| b[r].iter().all(u8::is_ascii_digit);
    if b.len() != 10 || b[4] != b'-' || b[7] != b'-' || !digits(0..4) || !digits(5..7) {
        return false;
    }
    if !digits(8..10) {
        return false;
    }
    let num = |r: std::ops::Range<usize>| s[r].parse::<u32>().unwrap_or(0);
    let (year, month, day) = (num(0..4), num(5..7), num(8..10));
    let leap = (year % 4 == 0 && year % 100 != 0) || year % 400 == 0;
    let days = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => return false,
    };
    year >= 1000 && (1..=days).contains(&day)
}
