// SPDX-License-Identifier: GPL-3.0-or-later
//! The apply side of the browser (plan §7.5, §9.1.6): the marker a prepared change leaves
//! (`pending-apply.json`, `sf_mod::apply`), the stored plan the detached helper applies, and
//! **Restart now** (N4: the request is written; the game quits only at its main menu).
//!
//! A change that cannot apply in the running game is prepared, not applied: the plan is
//! written beside the marker (`pending-plan.json`, this module's own document) and the game
//! shows its banner. `openforce-setup --apply-mods --wait-pid <pid>` waits for the game,
//! recovers any interrupted transaction, applies the stored plan and clears both files; it
//! is the same transaction the setup would have run in the background.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use sf_mod::txn::ApplyPlan;
use sf_mod::{LoadList, PendingApply, RepoState};
use sf_modrepo::store::RepoLayout;

/// The stored plan's file and format (ours; beside the marker).
pub const PLAN_NAME: &str = "pending-plan.json";
pub const PLAN_FORMAT: &str = "openforce.modpendingplan.v1";
pub const PLAN_MAX_BYTES: u64 = 8 * 1024 * 1024;

/// The path of the stored plan.
pub fn plan_path(root: &Path) -> PathBuf {
    RepoLayout::new(root).repo_dir().join(PLAN_NAME)
}

/// Store the plan the helper applies (atomically).
pub fn save_plan(root: &Path, plan: &ApplyPlan) -> Result<PathBuf, String> {
    let ops: Vec<serde_json::Value> = plan
        .ops
        .iter()
        .map(|op| {
            serde_json::json!({
                "op": op.op.as_str(),
                "id": op.id,
                "from": op.from_sha256,
                "to": op.to_sha256,
            })
        })
        .collect();
    let text = serde_json::to_string_pretty(&serde_json::json!({
        "format": PLAN_FORMAT,
        "ops": ops,
        "mods_json": plan.new_list.to_json(),
        "state_json": plan.new_state.to_json(),
    }))
    .map_err(|e| format!("cannot write the plan: {e}"))?;
    let path = plan_path(root);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("cannot create {}: {e}", parent.display()))?;
    }
    sf_mod::txn::write_bytes_atomic(&path, text.as_bytes())?;
    Ok(path)
}

/// Read the stored plan back.
pub fn load_plan(root: &Path) -> Result<Option<ApplyPlan>, String> {
    let path = plan_path(root);
    let bytes = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("cannot read {}: {e}", path.display())),
    };
    if bytes.len() as u64 > PLAN_MAX_BYTES {
        return Err(format!("{} is too big", path.display()));
    }
    let value: serde_json::Value = serde_json::from_slice(&bytes)
        .map_err(|e| format!("{} is not a plan: {e}", path.display()))?;
    if value.get("format").and_then(|v| v.as_str()) != Some(PLAN_FORMAT) {
        return Err(format!("{} is not a {PLAN_FORMAT}", path.display()));
    }
    let mut ops = Vec::new();
    for op in value
        .get("ops")
        .and_then(|v| v.as_array())
        .map(Vec::as_slice)
        .unwrap_or(&[])
    {
        let kind = op
            .get("op")
            .and_then(|v| v.as_str())
            .and_then(sf_mod::TxnOpKind::parse)
            .ok_or_else(|| format!("{} has a bad op", path.display()))?;
        ops.push(sf_mod::TxnOp {
            op: kind,
            id: op
                .get("id")
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .to_string(),
            from_sha256: op.get("from").and_then(|v| v.as_str()).map(str::to_string),
            to_sha256: op.get("to").and_then(|v| v.as_str()).map(str::to_string),
        });
    }
    let new_list = LoadList::parse(
        value
            .get("mods_json")
            .and_then(|v| v.as_str())
            .unwrap_or("{}")
            .as_bytes(),
    )?;
    let new_state = RepoState::parse(
        value
            .get("state_json")
            .and_then(|v| v.as_str())
            .unwrap_or("{}")
            .as_bytes(),
    )?;
    Ok(Some(ApplyPlan {
        ops,
        new_list,
        new_state,
    }))
}

/// Apply the stored plan after recovering an interrupted one, then clear the marker and the
/// plan. The helper's whole work.
pub fn apply_saved(root: &Path) -> Result<String, String> {
    let recovered = sf_mod::txn::recover(root)?;
    let Some(plan) = load_plan(root)? else {
        return Ok("nothing waits to be applied".to_string());
    };
    sf_mod::txn::apply(root, &plan)?;
    let _ = PendingApply::delete(root);
    let _ = std::fs::remove_file(plan_path(root));
    Ok(format!(
        "mod changes applied{}",
        if recovered.found {
            format!(
                " ({} step(s) of an interrupted change undone first)",
                recovered.undone_steps
            )
        } else {
            String::new()
        }
    ))
}

/// Wait for `pid` to end (up to `limit`), then apply the stored plan.
pub fn wait_then_apply(root: &Path, pid: Option<u32>, limit: Duration) -> Result<String, String> {
    if let Some(pid) = pid {
        let started = Instant::now();
        while sf_mod::pid_alive(pid) {
            if started.elapsed() >= limit {
                return Err(format!(
                    "the game (pid {pid}) is still running after {:.0} minutes",
                    limit.as_secs_f64() / 60.0
                ));
            }
            std::thread::sleep(Duration::from_millis(200));
        }
    }
    apply_saved(root)
}

/// Start the game again after an apply: with the join argument when the handover asked for a
/// relaunch into the host's lobby, else plainly. Returns what was started, for the log.
pub fn relaunch(root: &Path, join: Option<&str>) -> Result<String, String> {
    let game = crate::launcher::game_path(root, sf_install::exe_dir().as_deref());
    if !game.is_file() {
        return Err(format!("{} is missing", game.display()));
    }
    let mut command = std::process::Command::new(&game);
    if let Some(address) = join {
        command.arg("--join-lan").arg(address);
    }
    command
        .current_dir(sf_install::programs_dir(root))
        .spawn()
        .map(|child| {
            format!(
                "OpenForce started again (pid {}){}",
                child.id(),
                join.map(|address| format!(", joining {address}"))
                    .unwrap_or_default()
            )
        })
        .map_err(|e| format!("could not start {}: {e}", game.display()))
}

/// The apply marker's line for the window.
pub fn describe_pending(pending: &PendingApply) -> String {
    let what: Vec<String> = pending
        .actions
        .iter()
        .map(|action| format!("{} {}", action.op.as_str(), action.id))
        .collect();
    format!(
        "{} mod change(s) ready{}: {}",
        pending.actions.len(),
        if pending.restart {
            " - restart requested"
        } else {
            ""
        },
        what.join(", ")
    )
}

/// The apply page: the marker, and Restart now.
#[derive(Clone, Debug, Default)]
pub struct ApplyPage {
    pending: Option<PendingApply>,
    read_at: Option<Instant>,
}

impl ApplyPage {
    /// Read the marker now.
    pub fn load(&mut self, root: &Path) {
        self.pending = PendingApply::load(root).ok().flatten();
        self.read_at = Some(Instant::now());
    }

    /// Read it again at most every half second (the game may write it while the setup runs).
    pub fn poll(&mut self, root: &Path) {
        if self
            .read_at
            .is_some_and(|at| at.elapsed() < Duration::from_millis(500))
        {
            return;
        }
        self.load(root);
    }

    /// The page: the marker's actions and the one button.
    pub fn ui(&mut self, ui: &mut egui::Ui) -> Option<crate::repo::Action> {
        let pending = self.pending.as_ref()?;
        let mut action = None;
        egui::Frame::group(ui.style()).show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    egui::RichText::new(describe_pending(pending))
                        .small()
                        .color(ui.visuals().warn_fg_color),
                );
                if !pending.restart && ui.small_button("Restart now").clicked() {
                    action = Some(crate::repo::Action::RestartNow);
                }
                if pending.restart {
                    ui.label(
                        egui::RichText::new(
                            "restart requested: the game quits at its main menu, then the \
                             changes are applied",
                        )
                        .small(),
                    );
                }
            });
        });
        action
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("setup-apply-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn a_stored_plan_reads_back_the_same() {
        let root = scratch("roundtrip");
        let plan = ApplyPlan {
            ops: vec![sf_mod::TxnOp {
                op: sf_mod::TxnOpKind::Install,
                id: "demo".to_string(),
                from_sha256: None,
                to_sha256: Some("ab".repeat(32)),
            }],
            new_list: LoadList::default(),
            new_state: RepoState::default(),
        };
        save_plan(&root, &plan).unwrap();
        let read = load_plan(&root).unwrap().unwrap();
        assert_eq!(read.ops, plan.ops);
        assert_eq!(read.new_state.serial, plan.new_state.serial);
        // A file that is not a plan is refused, never half-read.
        std::fs::write(plan_path(&root), b"{\"format\":\"other\"}").unwrap();
        assert!(load_plan(&root).is_err());
        let _ = std::fs::remove_dir_all(&root);
    }
}
