//! Decide what a launch will do from one snapshot of the open windows.
//! The dry run, the cleanup prompt and the launch itself all follow this plan.
use std::collections::{HashMap, HashSet};

use anyhow::Result;

use super::{
    actions_layout::{find_reusable_client, visit_commands},
    actions_workspace::{
        CleanupPlan, EffectiveWorkspace, WorkspaceTarget, effective_workspaces, launch_targets,
        plan_cleanup,
    },
};
use crate::{
    config::{WindowSlot, Workset},
    hyprctl::{self, Client, TAG_PREFIX},
};

/// Entry index, slot ID (or command index) and tab number. Tab 0 is the slot's own window.
pub(super) type SlotKey = (usize, u32, usize);

pub(super) struct LaunchPlan {
    pub entries: Vec<EffectiveWorkspace>,
    pub targets: Vec<WorkspaceTarget>,
    pub clients: Vec<Client>,
    pub cleanup: CleanupPlan,
    pub reuse: bool,
    tags: HashMap<SlotKey, String>,
    // Slots with a suitable open window, as an index into `clients`.
    matches: HashMap<SlotKey, usize>,
}

/// The workspaces of a workset, with slot IDs that identify each slot.
pub(super) fn launch_entries(ws: &Workset) -> Vec<EffectiveWorkspace> {
    let mut entries = effective_workspaces(ws);
    for layout in entries.iter_mut().filter_map(|e| e.layout.as_mut()) {
        layout.make_slot_ids_unique();
    }
    entries
}

impl LaunchPlan {
    pub fn new(ws: &Workset, reuse: bool) -> Result<Self> {
        let clients = hyprctl::clients()?;
        let entries = launch_entries(ws);
        let targets = launch_targets(&entries)?;
        Self::build(entries, targets, clients, reuse)
    }

    pub fn build(
        entries: Vec<EffectiveWorkspace>,
        targets: Vec<WorkspaceTarget>,
        clients: Vec<Client>,
        reuse: bool,
    ) -> Result<Self> {
        let mut slots = Vec::new();
        for (index, entry) in entries.iter().enumerate() {
            visit_commands(entry, &mut |slot, tab| {
                slots.push(((index, slot.slot_id, tab), slot.clone()));
            });
        }
        let tags: HashMap<_, _> = slots
            .iter()
            .map(|(key, slot)| (*key, slot_tag(&entries[key.0], *key, slot)))
            .collect();

        let mut matches = HashMap::new();
        let mut claimed = HashSet::new();
        // Windows launched for a slot always go back to it, whatever their class.
        for (key, _) in &slots {
            let context = targets[key.0].context();
            let ours =
                |(_, c): &(usize, &Client)| !claimed.contains(&c.address) && c.has_tag(&tags[key]);
            let mut found = clients.iter().enumerate().filter(ours);
            let first = found.clone().next();
            if let Some((i, client)) = found.find(|(_, c)| context.matches(&c.workspace)).or(first)
            {
                claimed.insert(client.address.clone());
                matches.insert(*key, i);
            }
        }
        // Then match by class, leaving windows that belong to other slots until last.
        let mut avoid: HashSet<_> = clients
            .iter()
            .filter(|c| c.tags.iter().any(|t| t.starts_with(TAG_PREFIX)))
            .map(|c| c.address.clone())
            .collect();
        avoid.extend(claimed.iter().cloned());
        for (key, slot) in &slots {
            if matches.contains_key(key) {
                continue;
            }
            if let Some(client) = find_reusable_client(slot, &clients, &avoid)
                .or_else(|| find_reusable_client(slot, &clients, &claimed))
                && let Some(i) = clients.iter().position(|c| c.address == client.address)
            {
                claimed.insert(client.address.clone());
                avoid.insert(client.address.clone());
                matches.insert(*key, i);
            }
        }

        if !reuse {
            claimed.clear();
        }
        let cleanup = plan_cleanup(&targets, &claimed, &clients)?;
        Ok(Self {
            entries,
            targets,
            clients,
            cleanup,
            reuse,
            tags,
            matches,
        })
    }

    pub fn tag(&self, key: SlotKey) -> &str {
        &self.tags[&key]
    }

    /// An open window that suits this slot, even when reuse is off.
    pub fn matched(&self, key: SlotKey) -> Option<&Client> {
        self.matches.get(&key).map(|&i| &self.clients[i])
    }

    /// The window to reuse, as it is now. `None` if there is none or it has closed since.
    pub fn reusable(&self, key: SlotKey) -> Result<Option<Client>> {
        let Some(planned) = self.matched(key).filter(|_| self.reuse) else {
            return Ok(None);
        };
        Ok(hyprctl::clients()?
            .into_iter()
            .find(|c| c.address == planned.address && c.pid == planned.pid))
    }
}

/// Identify a slot across launches. Editing what it opens changes the tag, so a
/// window from before the edit is not mistaken for the new one.
fn slot_tag(entry: &EffectiveWorkspace, (index, id, tab): SlotKey, slot: &WindowSlot) -> String {
    let cwd = slot.cwd.as_ref().or(entry.cwd.as_ref());
    let cwd = cwd.map(|p| p.to_string_lossy()).unwrap_or_default();
    let (index, id, tab) = (index.to_string(), id.to_string(), tab.to_string());
    let class = slot.match_class.as_deref().unwrap_or_default();
    // FNV-1a. Windows outlive this process, so the hash must not change between builds.
    let hash = [&entry.id, &index, &id, &tab, &slot.command, class, &cwd]
        .iter()
        .flat_map(|part| part.bytes().chain([0]))
        .fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
            (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
        });
    format!("{TAG_PREFIX}{hash:016x}")
}
