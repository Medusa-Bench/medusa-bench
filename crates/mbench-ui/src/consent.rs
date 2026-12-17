// SPDX-License-Identifier: GPL-3.0-or-later
//! S-TESTER-UI (PLAN-TRUST R5): the "Use this runtime" consent card, as plain
//! logic the window drives.
//!
//! Binding rules kept here:
//! * the card opens only for `COPY_RECORD_MISSING`, `COPY_CONSENT_MISSING` and
//!   `COPY_RECORD_CHANGED`; every other code (the game build, an untrusted
//!   record, every validator refusal) never offers the button;
//! * the 12-character code is a [`RuntimeCode`], made only by parsing what the
//!   record step (`mbench setup record-copy`) printed, and the accept step can
//!   only send the code the card shows right now ([`Card::begin_accept`]);
//! * an accept refused because the copy changed in between drops the old code,
//!   shows that refusal and asks the record step for the new one;
//! * nothing here accepts by itself: only [`Card::begin_accept`], called from
//!   the button's click, starts the accept step.

/// The codes that open the card.
pub const CARD_CODES: [&str; 3] = ["COPY_RECORD_MISSING", "COPY_CONSENT_MISSING", "COPY_RECORD_CHANGED"];

/// The refusal of an accept whose code no longer matches the copy.
pub const STALE_CODE: &str = "COPY_CONSENT_PREFIX";

/// Most difference lines the card lists; the rest is a count.
pub const MAX_DIFF_LINES: usize = 8;

/// True for a code that opens the consent card.
pub fn opens_card(code: &str) -> bool {
    CARD_CODES.contains(&code)
}

/// The 12 lowercase hex characters the record step printed for this copy.
/// Only [`parse`] (and tests) make one, so the accept step can only send a
/// code that came from the tool's own record line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuntimeCode(String);

impl RuntimeCode {
    pub const LEN: usize = 12;

    fn from_tool(s: &str) -> Option<RuntimeCode> {
        (s.len() == Self::LEN && s.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))).then(|| RuntimeCode(s.to_string()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[cfg(test)]
impl RuntimeCode {
    pub fn for_test(s: &str) -> RuntimeCode {
        RuntimeCode::from_tool(s).expect("12 lowercase hex")
    }
}

/// What one run of the record step said.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Answer {
    /// `OK:` with the record line: the code, the named differences (when the
    /// copy changed) and whether this code is already accepted.
    Recorded { code: RuntimeCode, diff: Vec<String>, accepted: bool, family: Option<String> },
    /// `REFUSED CODE: ...` (the code only; the child's sentence is never shown).
    Refused { code: String },
    /// No usable answer (could not start, timed out, no record line).
    Failed,
}

/// One difference line, reduced to plain words and a short relative name
/// (uiwire2 A1: the tool's `extra` / `missing` / `changed` become `New file`,
/// `File removed` and `File changed`). Anything with a drive, a UNC or a parent
/// step, or with other characters, is dropped (SECUI-7: the window never
/// shows a path).
fn diff_line(l: &str) -> Option<String> {
    let l = l.strip_prefix("  ")?;
    let (kind, name) = l.split_once(": ")?;
    let words = match kind {
        "extra" => "New file",
        "missing" => "File removed",
        "changed" => "File changed",
        _ => return None,
    };
    let ok = !name.is_empty() && name.len() <= 96 && name.bytes().all(|b| b.is_ascii_alphanumeric() || b" ._-()+\\/".contains(&b)) && !name.contains("..") && !name.starts_with(['\\', '/']);
    ok.then(|| format!("{words}: {name}"))
}

/// S-GENERIC v2 (R6): the engine family the record step named (`Engine family: <stem>`),
/// exactly one such line with the stem shape `^[a-z][a-z0-9]{3,15}$`; anything else is none.
pub fn family_of(text: &str) -> Option<String> {
    let v: Vec<&str> = text.lines().filter_map(|l| l.strip_prefix(FAMILY_PREFIX)).collect();
    let [one] = v.as_slice() else { return None };
    let b = one.as_bytes();
    ((4..=16).contains(&b.len()) && b[0].is_ascii_lowercase() && b.iter().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())).then(|| one.to_string())
}

/// The record step's engine family line (`mbench setup record-copy`).
pub const FAMILY_PREFIX: &str = "Engine family: ";

/// Parse the whole stdout of `mbench setup record-copy [--accept <code>]`.
pub fn parse(text: &str) -> Answer {
    let last = text.lines().rev().find(|l| l.starts_with("OK: ") || l.starts_with("REFUSED "));
    match last {
        Some(l) if l.starts_with("REFUSED ") => {
            let head = l.trim_start_matches("REFUSED ").split_once(':').map_or("", |(c, _)| c);
            let code: String = head.chars().filter(|c| c.is_ascii_uppercase() || *c == '_' || c.is_ascii_digit()).take(40).collect();
            if code.is_empty() {
                Answer::Failed
            } else {
                Answer::Refused { code }
            }
        }
        Some(l) => {
            let codes: Vec<&str> = text.lines().filter_map(|x| x.strip_prefix("runtime record: ")).collect();
            let [one] = codes.as_slice() else { return Answer::Failed };
            let Some(code) = RuntimeCode::from_tool(one.trim_end()) else { return Answer::Failed };
            let diff = text.lines().filter_map(diff_line).collect();
            let accepted = l.starts_with("OK: This runtime is recorded and accepted.");
            Answer::Recorded { code, diff, accepted, family: family_of(text) }
        }
        None => Answer::Failed,
    }
}

/// Where the card is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Phase {
    /// The record step runs (no code shown, no button).
    Checking,
    /// The record step answered: the code (and differences) are on the card.
    Shown { code: RuntimeCode, diff: Vec<String>, accepted: bool },
    /// The accept step runs with the shown code.
    Accepting { code: RuntimeCode, diff: Vec<String> },
    /// The record or accept step refused with a code that offers no button.
    Refused { code: String },
    /// No usable answer: the card offers Check again only.
    Failed,
}

/// The consent card.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Card {
    /// The run or setup code that opened the card.
    pub trigger: String,
    pub phase: Phase,
    /// The last accept was refused because the copy changed after its code was shown.
    pub stale: bool,
    /// S-GENERIC v2 (R6): the engine family the record step named (inside the consent digest).
    pub family: Option<String>,
}

impl Card {
    /// A new card for `trigger`, in [`Phase::Checking`] (the caller starts the
    /// record step). `None` for every code that must not offer the button.
    pub fn open(trigger: &str) -> Option<Card> {
        opens_card(trigger).then(|| Card { trigger: trigger.to_string(), phase: Phase::Checking, stale: false, family: None })
    }

    /// The record step answered.
    pub fn on_check(&mut self, a: Answer) {
        if self.phase != Phase::Checking {
            return;
        }
        self.phase = match a {
            Answer::Recorded { code, diff, accepted, family } => {
                self.family = family;
                Phase::Shown { code, diff, accepted }
            }
            Answer::Refused { code } => Phase::Refused { code },
            Answer::Failed => Phase::Failed,
        };
    }

    /// Start the record step again (the Check again button, or after a stale accept).
    /// Drops any code on the card. `false` while a step runs.
    pub fn begin_check(&mut self) -> bool {
        if matches!(self.phase, Phase::Checking | Phase::Accepting { .. }) {
            return false;
        }
        self.phase = Phase::Checking;
        true
    }

    /// The button is offered: a code is shown and not accepted yet.
    pub fn can_accept(&self) -> bool {
        matches!(self.phase, Phase::Shown { accepted: false, .. })
    }

    /// The code on the card right now, when one is shown.
    pub fn shown_code(&self) -> Option<&RuntimeCode> {
        match &self.phase {
            Phase::Shown { code, .. } | Phase::Accepting { code, .. } => Some(code),
            _ => None,
        }
    }

    /// The click on "Use this runtime": returns exactly the code the card shows
    /// and moves to [`Phase::Accepting`]. `None` when no unaccepted code is shown.
    pub fn begin_accept(&mut self) -> Option<RuntimeCode> {
        let Phase::Shown { code, diff, accepted: false } = &self.phase else { return None };
        let (code, diff) = (code.clone(), diff.clone());
        self.phase = Phase::Accepting { code: code.clone(), diff };
        self.stale = false;
        Some(code)
    }

    /// The accept step answered. Returns `true` when the caller must run the
    /// record step again (the copy changed after the code was shown).
    pub fn on_accept(&mut self, a: Answer) -> bool {
        let Phase::Accepting { code: sent, diff } = &self.phase else { return false };
        let (sent, diff) = (sent.clone(), diff.clone());
        match a {
            Answer::Recorded { code, accepted: true, .. } if code == sent => {
                self.phase = Phase::Shown { code, diff, accepted: true };
                false
            }
            Answer::Refused { code } if code == STALE_CODE => {
                self.stale = true;
                self.phase = Phase::Checking;
                true
            }
            Answer::Refused { code } => {
                self.phase = Phase::Refused { code };
                false
            }
            _ => {
                self.phase = Phase::Failed;
                false
            }
        }
    }

    /// The copy is accepted: Start can go ahead.
    pub fn accepted(&self) -> bool {
        matches!(self.phase, Phase::Shown { accepted: true, .. })
    }

    /// A step runs.
    pub fn busy(&self) -> bool {
        matches!(self.phase, Phase::Checking | Phase::Accepting { .. })
    }

    /// The title of the card.
    pub fn title(&self) -> &'static str {
        match &self.phase {
            Phase::Refused { code } => crate::errors::lookup(code).title,
            _ if self.accepted() => "This runtime is accepted",
            _ if self.trigger == "COPY_RECORD_CHANGED" => "Your benchmark copy changed",
            _ => "Use this copy's runtime?",
        }
    }

    /// The card's body lines: (text, kind) with kind 0 = plain, 1 = note, 2 = good, 3 = bad.
    pub fn lines(&self) -> Vec<(String, u8)> {
        let mut v: Vec<(String, u8)> = Vec::new();
        if let Phase::Refused { code } = &self.phase {
            let en = crate::errors::lookup(code);
            v.push((en.what.to_string(), 0));
            if crate::errors::has_fix(&en) {
                v.push((format!("What to do: {}", en.fix), 1));
            }
            return v;
        }
        v.push((EXPLAIN.to_string(), 0));
        if self.stale {
            v.push((STALE_NOTE.to_string(), 3));
        }
        match &self.phase {
            Phase::Checking => v.push(("Checking this copy...".to_string(), 1)),
            Phase::Failed => v.push(("The copy could not be checked. Press Check again.".to_string(), 3)),
            Phase::Shown { code, diff, .. } | Phase::Accepting { code, diff } => {
                if let Some(f) = &self.family {
                    v.push((format!("{FAMILY_PREFIX}{f}"), 0));
                }
                v.push((format!("Runtime code: {}", code.as_str()), 0));
                if !diff.is_empty() {
                    v.push(("What changed since it was recorded:".to_string(), 0));
                    for d in diff.iter().take(MAX_DIFF_LINES) {
                        v.push((format!("  {d}"), 0));
                    }
                    if diff.len() > MAX_DIFF_LINES {
                        v.push((format!("  and {} more", diff.len() - MAX_DIFF_LINES), 0));
                    }
                }
                if matches!(self.phase, Phase::Accepting { .. }) {
                    v.push(("Saving your OK...".to_string(), 1));
                } else if self.accepted() {
                    v.push(("Accepted. Press Start to run on this copy.".to_string(), 2));
                }
            }
            Phase::Refused { .. } => {}
        }
        v
    }
}

/// The two sentences on what accepting means.
pub const EXPLAIN: &str = "This benchmark copy is not the one Medusa Bench was tested on. Results on it are marked \"untested runtime\" and cannot be submitted yet.";

/// After an accept refused because the copy changed in between.
pub const STALE_NOTE: &str = "The copy changed after the code was shown, so nothing was accepted. Check the new code below.";

#[cfg(test)]
mod tests {
    use super::*;

    const OUT_NEW: &str = "runtime record: 3f9a1c2b7d10\nOK: This runtime is recorded but not accepted yet. To run it as an untested runtime, run: mbench setup record-copy --accept 3f9a1c2b7d10\n";
    const OUT_CHANGED: &str = "runtime record: aa00bb11cc22\n  extra: bin\\new.dll\n  changed: OptiScaler.ini\n  missing: C:\\Users\\x\\a.dll\n  changed: ..\\up.dll\nOK: This copy changed since it was recorded (see the list above). To use it as it is now, run: mbench setup record-copy --accept aa00bb11cc22\n";
    const OUT_ACCEPTED: &str = "runtime record: 3f9a1c2b7d10\nOK: This runtime is recorded and accepted. Runs on it are labelled untested runtime.\n";
    const OUT_STALE: &str = "REFUSED COPY_CONSENT_PREFIX: Those characters do not match this copy as it is now. Run mbench setup record-copy again and type the characters it shows.\n";

    /// S-GENERIC v2 (R6): the card shows the engine family line the record step printed.
    #[test]
    fn the_card_shows_the_engine_family() {
        let out = format!("Engine family: clancy\n  environment names: CLANCY_CACHE_DIR, CLANCY_DATA_DIR\n{OUT_NEW}");
        assert!(matches!(parse(&out), Answer::Recorded { family: Some(ref f), .. } if f == "clancy"));
        let mut card = Card::open("COPY_RECORD_MISSING").unwrap();
        card.on_check(parse(&out));
        assert!(card.lines().iter().any(|(l, _)| l == "Engine family: clancy"), "{:?}", card.lines());
        for bad in ["Engine family: Clancy\n", "Engine family: a b\n", "Engine family: clancy\nEngine family: larp\n", "Engine family: abc\n"] {
            assert_eq!(family_of(bad), None, "{bad}");
        }
        let mut plain = Card::open("COPY_RECORD_MISSING").unwrap();
        plain.on_check(parse(OUT_NEW));
        assert!(!plain.lines().iter().any(|(l, _)| l.starts_with("Engine family")));
    }

    #[test]
    fn parse_reads_the_code_the_differences_and_the_refusal() {
        assert_eq!(parse(OUT_NEW), Answer::Recorded { code: RuntimeCode::for_test("3f9a1c2b7d10"), diff: vec![], accepted: false, family: None });
        let Answer::Recorded { code, diff, accepted, .. } = parse(OUT_CHANGED) else { panic!() };
        assert_eq!((code.as_str(), accepted), ("aa00bb11cc22", false));
        assert_eq!(diff, vec!["New file: bin\\new.dll".to_string(), "File changed: OptiScaler.ini".to_string()], "plain words; paths and parent steps are dropped");
        let Answer::Recorded { diff, .. } = parse("runtime record: aa00bb11cc22\n  missing: bin\\old.dll\n  odd: x\nOK: changed\n") else { panic!() };
        assert_eq!(diff, vec!["File removed: bin\\old.dll".to_string()]);
        assert!(matches!(parse(OUT_ACCEPTED), Answer::Recorded { accepted: true, .. }));
        assert_eq!(parse(OUT_STALE), Answer::Refused { code: STALE_CODE.into() });
        assert_eq!(parse("REFUSED GAME_BUILD_DIFFERS: x\n"), Answer::Refused { code: "GAME_BUILD_DIFFERS".into() });
        // A code that is not exactly 12 lowercase hex, two record lines, or no final line: no code at all.
        for bad in ["runtime record: 3F9A1C2B7D10\nOK: x\n", "runtime record: 3f9a1c2b7d1\nOK: x\n", "runtime record: 3f9a1c2b7d10x\nOK: x\n", "runtime record: 3f9a1c2b7d10\nruntime record: 3f9a1c2b7d11\nOK: x\n", "runtime record: 3f9a1c2b7d10\n", "OK: x\n", ""] {
            assert_eq!(parse(bad), Answer::Failed, "{bad:?}");
        }
    }

    /// Rule: the forbidden codes never open the card, so they never offer the button.
    #[test]
    fn forbidden_codes_never_offer_the_button() {
        for c in ["GAME_BUILD_DIFFERS", "COPY_RECORD_UNTRUSTED", "COPY_RECORD_WEAK_ACL", "RECORD_NOT_CLEAN", "RECORD_MFG_FOLDER", "RECORD_PROXY_SLOT", "RECORD_ASI_IN_BIN", "RECORD_OPTI_POLICY", "RECORD_WALK", "RECORD_GAME_DIR_MISSING", "RECORD_GAME_RUNNING", "RECORD_RUN_LEFTOVER", "ARM_GATE_REFUSED", "COPY_CONSENT_PREFIX", ""] {
            assert!(Card::open(c).is_none(), "{c}");
        }
        // A forbidden code from the record step itself: no button, its own card text.
        for c in ["GAME_BUILD_DIFFERS", "COPY_RECORD_UNTRUSTED", "RECORD_NOT_CLEAN", "RECORD_OPTI_POLICY", "RECORD_RUN_LEFTOVER"] {
            let mut card = Card::open("COPY_RECORD_MISSING").unwrap();
            card.on_check(Answer::Refused { code: c.into() });
            assert!(!card.can_accept() && card.begin_accept().is_none(), "{c}");
            let en = crate::errors::lookup(c);
            assert_eq!(card.title(), en.title);
            assert!(card.lines().iter().any(|(t, _)| t.contains(en.fix)), "{c}");
            assert!(!card.lines().iter().any(|(t, _)| t.contains("Runtime code")), "{c}");
        }
    }

    /// Rule: no accept without the click, and the click sends exactly the code shown.
    #[test]
    fn no_accept_without_the_click_and_only_the_shown_code() {
        let mut card = Card::open("COPY_CONSENT_MISSING").unwrap();
        assert!(!card.can_accept() && card.begin_accept().is_none(), "nothing shown yet");
        card.on_check(parse(OUT_NEW));
        assert!(card.can_accept() && !card.accepted());
        assert!(card.lines().iter().any(|(t, _)| t == "Runtime code: 3f9a1c2b7d10"));
        // Checking again or a late answer never accepts.
        card.on_check(parse(OUT_ACCEPTED));
        assert!(!card.accepted(), "an answer outside Checking is ignored");
        assert_eq!(card.begin_accept(), Some(RuntimeCode::for_test("3f9a1c2b7d10")));
        assert!(card.begin_accept().is_none(), "one click, one accept");
        // An accept answer for another code is not taken as the OK.
        let mut other = card.clone();
        assert!(!other.on_accept(parse("runtime record: 000000000000\nOK: This runtime is recorded and accepted. x\n")));
        assert!(!other.accepted() && other.phase == Phase::Failed);
        assert!(!card.on_accept(parse(OUT_ACCEPTED)));
        assert!(card.accepted() && !card.can_accept());
        assert!(card.lines().iter().any(|(t, k)| t.starts_with("Accepted.") && *k == 2));
    }

    /// Rule: a code from an earlier screen is never reused; a stale accept shows
    /// the refusal and asks for the new code.
    #[test]
    fn stale_code_is_refused_and_refreshed() {
        let mut card = Card::open("COPY_RECORD_MISSING").unwrap();
        card.on_check(parse(OUT_NEW));
        card.begin_accept().unwrap();
        assert!(card.on_accept(parse(OUT_STALE)), "the caller runs the record step again");
        assert!(card.stale && card.phase == Phase::Checking && card.shown_code().is_none());
        assert!(card.begin_accept().is_none(), "the old code is gone");
        assert!(card.lines().iter().any(|(t, _)| t == STALE_NOTE));
        card.on_check(parse(OUT_CHANGED));
        assert_eq!(card.shown_code().map(|c| c.as_str()), Some("aa00bb11cc22"));
        assert!(card.lines().iter().any(|(t, _)| t == "  New file: bin\\new.dll"));
        assert_eq!(card.begin_accept().map(|c| c.as_str().to_string()), Some("aa00bb11cc22".into()));
        // A fresh card for a new trigger starts without any code.
        let fresh = Card::open("COPY_RECORD_CHANGED").unwrap();
        assert!(fresh.shown_code().is_none() && fresh.title() == "Your benchmark copy changed");
    }

    #[test]
    fn other_accept_refusals_end_without_a_button() {
        let mut card = Card::open("COPY_RECORD_MISSING").unwrap();
        card.on_check(parse(OUT_NEW));
        card.begin_accept().unwrap();
        assert!(!card.on_accept(Answer::Refused { code: "COPY_RECORD_WEAK_ACL".into() }));
        assert!(!card.can_accept() && card.title() == crate::errors::lookup("COPY_RECORD_WEAK_ACL").title);
        assert!(card.begin_check(), "Check again is offered");
        assert!(!card.begin_check(), "not twice while it runs");
    }
}
