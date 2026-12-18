//! Reversible, revision-bound proposals for declared JSON documents.
//! This module does not publish, approve takes, or infer narrative facts.
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Proposal {
    pub version: u32,
    pub base_revision: String,
    pub intent: String,
    pub before: Value,
    pub after: Value,
}

pub fn revision(document: &Value) -> String {
    blake3::hash(&serde_json::to_vec(document).expect("JSON value serializes")).to_hex().to_string()
}

pub fn propose(before: Value, after: Value, intent: String) -> Result<Proposal, String> {
    if intent.trim().is_empty() || before == after {
        return Err("proposal requires intent and a change".into());
    }
    Ok(Proposal { version: 1, base_revision: revision(&before), intent, before, after })
}

/// Returns a candidate only; the caller must validate and explicitly publish it.
pub fn candidate(current: &Value, proposal: &Proposal, protected: bool) -> Result<Value, String> {
    if protected { return Err("protected document".into()); }
    if proposal.version != 1 || proposal.intent.trim().is_empty() || proposal.before == proposal.after {
        return Err("invalid proposal".into());
    }
    if revision(current) != proposal.base_revision || current != &proposal.before {
        return Err("stale proposal".into());
    }
    Ok(proposal.after.clone())
}

pub fn reverse(proposal: &Proposal) -> Result<Proposal, String> {
    candidate(&proposal.before, proposal, false)?;
    propose(proposal.after.clone(), proposal.before.clone(), format!("Reverse: {}", proposal.intent))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn reversible_candidate() {
        let a = json!({"camera":"wide"});
        let b = json!({"camera":"close"});
        let p = propose(a.clone(), b.clone(), "Closer view".into()).unwrap();
        assert_eq!(candidate(&a, &p, false).unwrap(), b);
        assert_eq!(candidate(&b, &reverse(&p).unwrap(), false).unwrap(), a);
    }
    #[test]
    fn stale_and_protected_rejected() {
        let a = json!({"camera":"wide"});
        let p = propose(a.clone(), json!({"camera":"close"}), "Closer view".into()).unwrap();
        assert!(candidate(&a, &p, true).is_err());
        assert!(candidate(&json!({"camera":"other"}), &p, false).is_err());
    }
    #[test]
    fn rejects_noop_and_tampered_base() {
        let a = json!({"camera":"wide"});
        assert!(propose(a.clone(), a.clone(), "No change".into()).is_err());
        let mut p = propose(a.clone(), json!({"camera":"close"}), "Closer view".into()).unwrap();
        p.base_revision = "invalid".into();
        assert!(candidate(&a, &p, false).is_err());
        assert!(reverse(&p).is_err());
    }
}
