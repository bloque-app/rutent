//! The deployment's live calls and settings (`T-030-14`), which the scenario assembly made for the scenarios.
//!
//! **The operator's settings the deployment starts with.** Each exchange tuple's slippage limit and each public node's
//! settings ([`crate::settings::FirstStart`]) are set through the operator's decided command (`T-020-49`) by the login
//! the settings name, over the transport's own entry point ([`CoreHost::answer`], `T-030-03`): the revocation list,
//! the register's roles and policy's decision all hold as for a call from outside, and the log holds the decision, the
//! effect and its result. A setting is sent only where the log holds none for its tuple or node, so it is set at the
//! first start that finds it missing; after that, Core's reopen rebuilds it from the log (`schedule::reopen`), and a
//! later change is the operator's own `set_setting`. A refusal stops the start: the deployment never runs on settings
//! other than the ones its operator wrote and policy permitted.
//!
//! **Reapply and the record retry.** Core puts the operator's catalogue settings back itself after the deployment's
//! own catalogue edits: the host's holding accounts are listed inside Core's reopen, first, and the settings rebuilt
//! from the log are applied after them (`schedule::reopen`, steps 1 and 2). A setting set live reaches the catalogue,
//! the segments' record retry and the rest through [`rutent_core_orch::settings::Targets`], which
//! `set_setting` hands Core whole. The host's releases (`T-030-16`), admitted live or again at start-up, change
//! the catalogue's advertisements and list no node, so no operator listing needs putting back after them; whatever
//! lists a node after Core's reopen must apply Core's listings after it
//! ([`rutent_core_orch::settings::Settings::apply_listings`]).

use rutent_contracts::core_internal::OperatorSetting;
use serde_json::{Value, json};

use crate::settings::FirstStart;
use crate::{CoreHost, StartRefused};

impl CoreHost {
    /// Sets each of `first`'s settings that the log holds none for, through the operator's decided command by
    /// `first.by`; names each one the log holds otherwise, and leaves it to the log.
    pub(crate) fn set_first_settings(&mut self, first: &FirstStart) -> Result<(), StartRefused> {
        let mut asked = Vec::new();
        // The operator's slippage limits alone, as the log's decided changes set them: overlaid on a base that names
        // none, so a limit the deployment's own bounds might name is never read as the log's.
        let mut bare = self.base_bounds.clone();
        bare.slippage_limits.clear();
        let logged = self.settings.bounds(&bare).slippage_limits;
        for limit in &first.slippage_limits {
            let held = logged.iter().find(|l| l.tuple == limit.tuple);
            match held {
                None => asked.push(OperatorSetting::SlippageLimit {
                    limit: limit.clone(),
                }),
                Some(held) if held == limit => {}
                Some(held) => eprintln!(
                    "rutent-core-host: the log's slippage limit for {} stands ({} bps), not the settings' ({} bps)",
                    json!(limit.tuple),
                    json!(held.max_bps),
                    json!(limit.max_bps),
                ),
            }
        }
        for node in &first.public_nodes {
            let confirmations = node.confirmations.map(u64::from);
            match self.settings.public_node(&node.node.network) {
                None => asked.push(OperatorSetting::PublicNode {
                    node: node.node.clone(),
                    listed: node.listed,
                    confirmations: node.confirmations,
                }),
                Some(held) if held.listed == node.listed && held.confirmations == confirmations => {
                }
                Some(held) => eprintln!(
                    "rutent-core-host: the log's settings for the public node {} stand ({held:?}), not the settings'",
                    node.node.network,
                ),
            }
        }
        for setting in asked {
            let body = json!({ "role": "operator", "setting": setting });
            let (status, answer) =
                self.answer(&first.by, "set_setting", body.to_string().as_bytes());
            let answer: Value = serde_json::from_slice(&answer).unwrap_or(Value::Null);
            if status != 200 || answer.get("done").is_none() {
                return Err(StartRefused::FirstStart(format!(
                    "{} refused ({status}): {answer}",
                    body["setting"]
                )));
            }
        }
        Ok(())
    }
}
