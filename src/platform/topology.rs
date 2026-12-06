//! Assessment of normalized backing graphs. Untrusted snapshots never authorize device access.
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    io::Read,
    path::Path,
};

pub const MAX_BYTES: usize = 1024 * 1024;
pub const MAX_NODES: usize = 1024;
const MAX_EDGES: usize = 4096;

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Platform {
    Macos,
    Windows,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Kind {
    PhysicalMedia,
    Partition,
    Container,
    Volume,
    VirtualMedia,
    UnresolvedMedia,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Node {
    pub id: String,
    pub kind: Kind,
    pub parents: Vec<String>,
    pub backing_complete: Option<bool>,
    pub critical: Option<bool>,
    pub mounted: Option<bool>,
    pub busy: Option<bool>,
    pub read_only: Option<bool>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Snapshot {
    pub schema_version: u32,
    pub platform: Platform,
    pub collection_complete: Option<bool>,
    pub nodes: Vec<Node>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Reason {
    NativeOperationsUnavailable,
    ExclusiveInsertionBindingMissing,
    TopologyIncomplete,
    SystemOrUnknown,
    BusyOrUnknown,
    ReadOnlyOrUnknown,
}

#[derive(Debug, Serialize)]
pub struct Finding {
    pub reason: Reason,
    /// A snapshot-local witness, not a device path or identity capability.
    pub witness: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct MediaAssessment {
    pub node: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) root_kind: Option<Kind>,
    pub findings: Vec<Finding>,
}

#[derive(Debug, Serialize)]
pub struct Report {
    schema_version: u32,
    platform: Platform,
    physical_operations_available: bool,
    media: Vec<MediaAssessment>,
}
impl Report {
    pub fn media(&self) -> &[MediaAssessment] {
        &self.media
    }
}

fn id_valid(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 96
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_.:-".contains(&b))
}

pub fn parse(bytes: &[u8]) -> Result<Report> {
    ensure!(bytes.len() <= MAX_BYTES, "topology snapshot exceeds 1 MiB");
    let snapshot: Snapshot = serde_json::from_slice(bytes).context("invalid topology snapshot")?;
    ensure!(
        matches!(snapshot.schema_version, 1 | 2),
        "unsupported topology schema"
    );
    assess(snapshot)
}

pub(crate) fn assess(snapshot: Snapshot) -> Result<Report> {
    let Snapshot {
        nodes,
        collection_complete,
        platform,
        schema_version,
    } = snapshot;
    ensure!(
        (schema_version == 2 || !nodes.is_empty()) && nodes.len() <= MAX_NODES,
        "invalid topology node count"
    );
    let mut indices = HashMap::new();
    let mut physical = Vec::new();
    let mut edges = 0;
    for (i, node) in nodes.iter().enumerate() {
        ensure!(id_valid(&node.id), "invalid topology node identifier");
        ensure!(
            indices.insert(node.id.as_str(), i).is_none(),
            "duplicate topology node"
        );
        ensure!(
            schema_version == 2 || node.kind != Kind::UnresolvedMedia,
            "unresolved roots require topology schema 2"
        );
        if matches!(node.kind, Kind::PhysicalMedia | Kind::UnresolvedMedia) {
            ensure!(
                node.parents.is_empty(),
                "physical media cannot have backing parents"
            );
            physical.push(i);
        } else {
            ensure!(
                !node.parents.is_empty(),
                "nonphysical node has unresolved backing"
            );
        }
        edges += node.parents.len();
        ensure!(edges <= MAX_EDGES, "too many topology edges");
    }
    ensure!(
        schema_version == 2 || !physical.is_empty(),
        "topology has no physical backing media"
    );
    let mut children = vec![Vec::new(); nodes.len()];
    let mut pending = vec![0; nodes.len()];
    for (i, node) in nodes.iter().enumerate() {
        let mut seen = HashSet::new();
        for parent in &node.parents {
            let parent = *indices
                .get(parent.as_str())
                .context("unresolved topology parent")?;
            ensure!(
                parent != i && seen.insert(parent),
                "self or duplicate topology edge"
            );
            children[parent].push(i);
            pending[i] += 1;
        }
    }
    // Iterative propagation bounds stack usage even for deliberately deep graphs.
    // At most 1024 * 16 u64s (~128 KiB) hold physical ancestor membership.
    let words = physical.len().div_ceil(64);
    let mut ancestors = vec![vec![0_u64; words]; nodes.len()];
    let mut queue = VecDeque::new();
    for (ordinal, &node) in physical.iter().enumerate() {
        ancestors[node][ordinal / 64] |= 1 << (ordinal % 64);
        queue.push_back(node);
    }
    let mut visited = 0;
    while let Some(parent) = queue.pop_front() {
        visited += 1;
        let inherited = ancestors[parent].clone();
        for &child in &children[parent] {
            for (word, inherited) in ancestors[child].iter_mut().zip(&inherited) {
                *word |= inherited;
            }
            pending[child] -= 1;
            if pending[child] == 0 {
                queue.push_back(child);
            }
        }
    }
    ensure!(visited == nodes.len(), "cyclic topology graph");
    let incomplete = collection_complete != Some(true)
        || nodes.iter().any(|node| node.kind == Kind::UnresolvedMedia)
        || nodes.iter().any(|node| node.backing_complete != Some(true));
    let mut media = Vec::with_capacity(physical.len());
    for (ordinal, &node) in physical.iter().enumerate() {
        let mut findings = vec![
            Finding {
                reason: Reason::NativeOperationsUnavailable,
                witness: None,
            },
            Finding {
                reason: Reason::ExclusiveInsertionBindingMissing,
                witness: None,
            },
        ];
        if incomplete {
            findings.push(Finding {
                reason: Reason::TopologyIncomplete,
                witness: None,
            });
        }
        for (i, descendant) in nodes.iter().enumerate() {
            if ancestors[i][ordinal / 64] & (1 << (ordinal % 64)) == 0 {
                continue;
            }
            for (condition, reason) in [
                (descendant.critical != Some(false), Reason::SystemOrUnknown),
                (
                    descendant.mounted != Some(false) || descendant.busy != Some(false),
                    Reason::BusyOrUnknown,
                ),
                (
                    descendant.read_only != Some(false),
                    Reason::ReadOnlyOrUnknown,
                ),
            ] {
                if condition && !findings.iter().any(|finding| finding.reason == reason) {
                    findings.push(Finding {
                        reason,
                        witness: Some(descendant.id.clone()),
                    });
                }
            }
        }
        media.push(MediaAssessment {
            node: nodes[node].id.clone(),
            root_kind: (schema_version == 2).then_some(nodes[node].kind),
            findings,
        });
    }
    Ok(Report {
        schema_version,
        platform,
        physical_operations_available: false,
        media,
    })
}

pub fn inspect_file(path: &Path) -> Result<Report> {
    let file = crate::platform::open_regular(path).context("open regular topology snapshot")?;
    let mut bytes = Vec::new();
    file.take((MAX_BYTES + 1) as u64).read_to_end(&mut bytes)?;
    parse(&bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};
    fn fixture(platform: &str) -> Value {
        serde_json::from_str(if platform == "macos" {
            include_str!("../../tests/fixtures/topology/macos-apfs.json")
        } else {
            include_str!("../../tests/fixtures/topology/windows-virtual-spanned.json")
        })
        .unwrap()
    }
    fn report(value: &Value) -> Report {
        parse(&serde_json::to_vec(value).unwrap()).unwrap()
    }
    fn has(report: &Report, media: &str, reason: Reason) -> bool {
        report
            .media
            .iter()
            .find(|entry| entry.node == media)
            .unwrap()
            .findings
            .iter()
            .any(|f| f.reason == reason)
    }
    #[test]
    fn all_backing_disks_of_critical_containers_spanned_and_virtual_volumes_are_protected() {
        for platform in ["macos", "windows"] {
            let r = report(&fixture(platform));
            assert!(!r.physical_operations_available);
            for media in ["ssd-a", "ssd-b"] {
                assert!(has(&r, media, Reason::SystemOrUnknown));
                assert!(has(&r, media, Reason::BusyOrUnknown));
                assert!(
                    r.media
                        .iter()
                        .find(|entry| entry.node == media)
                        .unwrap()
                        .findings
                        .iter()
                        .any(|f| f.witness.is_some())
                );
            }
            assert!(!has(&r, "tf1-fixture", Reason::SystemOrUnknown));
            assert!(has(&r, "tf1-fixture", Reason::NativeOperationsUnavailable));
            assert!(has(
                &r,
                "tf1-fixture",
                Reason::ExclusiveInsertionBindingMissing
            ));
        }
    }
    #[test]
    fn missing_critical_busy_and_read_only_flags_never_mean_clear() {
        for (key, reason) in [
            ("critical", Reason::SystemOrUnknown),
            ("mounted", Reason::BusyOrUnknown),
            ("busy", Reason::BusyOrUnknown),
            ("read_only", Reason::ReadOnlyOrUnknown),
        ] {
            let mut value = fixture("macos");
            let node = value["nodes"]
                .as_array_mut()
                .unwrap()
                .iter_mut()
                .find(|n| n["id"] == "tf1-partition")
                .unwrap();
            node.as_object_mut().unwrap().remove(key);
            assert!(has(&report(&value), "tf1-fixture", reason));
        }
        for key in ["collection_complete", "backing_complete"] {
            let mut value = fixture("macos");
            if key == "collection_complete" {
                value[key] = Value::Null;
            } else {
                value["nodes"][0][key] = json!(false);
            }
            let r = report(&value);
            assert!(r.media.iter().all(|m| {
                m.findings
                    .iter()
                    .any(|f| f.reason == Reason::TopologyIncomplete)
            }));
        }
    }
    #[test]
    fn malformed_partial_and_cyclic_graphs_are_rejected_as_a_whole() {
        let mut cases = Vec::new();
        let mut value = fixture("macos");
        value["schema_version"] = json!(3);
        cases.push(value);
        let mut value = fixture("macos");
        value["platform"] = json!("linux");
        cases.push(value);
        let mut value = fixture("macos");
        value["nodes"][0]["mounted"] = json!("false");
        cases.push(value);
        let mut value = fixture("macos");
        value["nodes"][3]["parents"] = json!(["missing"]);
        cases.push(value);
        let mut value = fixture("macos");
        value["nodes"][3]["parents"] = json!([]);
        cases.push(value);
        let mut value = fixture("macos");
        value["nodes"][3]["parents"] = json!(["ssd-a", "ssd-a"]);
        cases.push(value);
        let mut value = fixture("macos");
        value["nodes"][0]["parents"] = json!(["apfs-container"]);
        cases.push(value);
        let mut value = fixture("macos");
        value["nodes"][3]["parents"] = json!(["apfs-container"]);
        cases.push(value);
        let mut value = fixture("macos");
        value["nodes"][1]["id"] = json!("ssd-a");
        cases.push(value);
        let mut value = fixture("macos");
        value["physical_operations_available"] = json!(true);
        cases.push(value);
        for value in cases {
            assert!(
                parse(&serde_json::to_vec(&value).unwrap()).is_err(),
                "{value}"
            );
        }
        assert!(parse(&vec![b' '; MAX_BYTES + 1]).is_err());
    }
    #[test]
    fn deep_graphs_fit_small_stacks_and_count_limits_are_enforced() {
        let mut nodes = Vec::new();
        for i in 0..MAX_NODES {
            nodes.push(json!({"id":format!("node-{i}"),"kind":if i==0 {"physical_media"}else{"volume"},
                "parents":if i==0 {vec![]}else{vec![format!("node-{}",i-1)]},
                "backing_complete":true,"critical":i==MAX_NODES-1,"mounted":false,"busy":false,"read_only":false}));
        }
        let bytes=serde_json::to_vec(&json!({"schema_version":1,"platform":"macos","collection_complete":true,"nodes":nodes})).unwrap();
        let r = std::thread::Builder::new()
            .stack_size(256 * 1024)
            .spawn(move || parse(&bytes).unwrap())
            .unwrap()
            .join()
            .unwrap();
        assert!(has(&r, "node-0", Reason::SystemOrUnknown));
        nodes.push(json!({"id":"extra","kind":"physical_media","parents":[]}));
        assert!(
            parse(
                &serde_json::to_vec(&json!({"schema_version":1,"platform":"macos","nodes":nodes}))
                    .unwrap()
            )
            .is_err()
        );
    }
}
