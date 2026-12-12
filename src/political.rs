use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Context, Result, bail};
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::history::utc_now_ms;
use crate::model::Snapshot;
use crate::proto::{
    AffiliationEdge, AffiliationGroup, AffiliationKind, AffiliationRelationKind,
    PlayerIdentityRecord, RelationshipGraphHead, TabPlayerEntry,
};

pub const FORMAT: &str = "nodes_towns_v1";

#[derive(Clone, Debug, PartialEq)]
pub struct RelationshipGraph {
    pub head: RelationshipGraphHead,
    pub players: Vec<PlayerIdentityRecord>,
    pub affiliations: Vec<AffiliationGroup>,
    pub edges: Vec<AffiliationEdge>,
    compatibility_tabs: BTreeMap<String, TabPlayerEntry>,
}

impl RelationshipGraph {
    pub fn enrich_online_snapshot(&self, snapshot: &mut Snapshot) {
        for (uuid, tab) in &mut snapshot.tab_players {
            let Some(authoritative) = self.compatibility_tabs.get(uuid) else {
                continue;
            };
            tab.display_name = authoritative.display_name.clone();
            tab.scoreboard_prefix = authoritative.scoreboard_prefix.clone();
            tab.scoreboard_color_rgb = authoritative.scoreboard_color_rgb;
        }
    }
}

pub fn parse_nodes_towns(body: &[u8]) -> Result<RelationshipGraph> {
    let root: Value = serde_json::from_slice(body)?;
    let root = root.as_object().context("root_not_object")?;
    let residents = object_field(root, "residents")?;
    let towns = object_field(root, "towns")?;
    let nations = object_field(root, "nations")?;

    let mut town_ids = BTreeMap::new();
    let mut nation_ids = BTreeMap::new();
    for (name, value) in towns {
        if let Some(id) = group_id("town", value) {
            town_ids.insert(name.clone(), id);
        }
    }
    for (name, value) in nations {
        if let Some(id) = group_id("nation", value) {
            nation_ids.insert(name.clone(), id);
        }
    }

    let mut affiliations = Vec::new();
    for (name, value) in towns {
        let Some(id) = town_ids.get(name) else {
            continue;
        };
        let parent = nations.iter().find_map(|(nation_name, nation)| {
            string_array(nation.get("towns"))
                .iter()
                .any(|town| town == name)
                .then(|| nation_ids.get(nation_name).cloned())
                .flatten()
        });
        affiliations.push(AffiliationGroup {
            affiliation_id: id.clone(),
            kind: AffiliationKind::Town as i32,
            name: name.clone(),
            parent_affiliation_id: parent,
            color_rgb: color_rgb(value.get("color")),
            attributes: BTreeMap::new().into_iter().collect(),
        });
    }
    for (name, value) in nations {
        let Some(id) = nation_ids.get(name) else {
            continue;
        };
        affiliations.push(AffiliationGroup {
            affiliation_id: id.clone(),
            kind: AffiliationKind::Nation as i32,
            name: name.clone(),
            parent_affiliation_id: None,
            color_rgb: color_rgb(value.get("color")),
            attributes: BTreeMap::new().into_iter().collect(),
        });
    }
    affiliations.sort_by(|left, right| left.affiliation_id.cmp(&right.affiliation_id));

    let mut players = Vec::new();
    let mut compatibility_tabs = BTreeMap::new();
    for (raw_uuid, value) in residents {
        let Ok(uuid) = Uuid::parse_str(raw_uuid.trim()) else {
            continue;
        };
        let Some(name) = value
            .get("name")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|name| !name.is_empty())
        else {
            continue;
        };
        let uuid = uuid.hyphenated().to_string().to_lowercase();
        let town_name = nonempty_string(value.get("town"));
        let nation_name = nonempty_string(value.get("nation"));
        let mut affiliation_ids = Vec::new();
        if let Some(id) = town_name.and_then(|town| town_ids.get(town)) {
            affiliation_ids.push(id.clone());
        }
        if let Some(id) = nation_name.and_then(|nation| nation_ids.get(nation)) {
            affiliation_ids.push(id.clone());
        }

        let town_color = town_name
            .and_then(|town| towns.get(town))
            .and_then(|town| color_rgb(town.get("color")));
        let prefix = town_name.map(|town| format!("[{town}]"));
        let compatibility = TabPlayerEntry {
            uuid: Some(uuid.clone()),
            name: Some(name.to_owned()),
            display_name: Some(match town_name {
                Some(town) => format!("[{town}] {name}"),
                None => name.to_owned(),
            }),
            prefixed_name: prefix.clone(),
            scoreboard_prefix: prefix,
            scoreboard_color_rgb: town_color,
            ..Default::default()
        };
        compatibility_tabs.insert(uuid.clone(), compatibility.clone());
        players.push(PlayerIdentityRecord {
            player_id: uuid.clone(),
            uuid: Some(uuid),
            name: name.to_owned(),
            aliases: Vec::new(),
            affiliation_ids,
            compatibility_tab_entry: Some(compatibility),
            uuid_source_kind: Some(crate::proto::PlayerUuidSourceKind::ExternalSource as i32),
        });
    }
    players.sort_by(|left, right| left.player_id.cmp(&right.player_id));

    let mut edges = BTreeSet::new();
    collect_edges(towns, &town_ids, &mut edges);
    collect_edges(nations, &nation_ids, &mut edges);
    let edges = edges
        .into_iter()
        .map(|(from, to, relation)| AffiliationEdge {
            from_affiliation_id: from,
            to_affiliation_id: to,
            relation,
        })
        .collect::<Vec<_>>();

    let digest = Sha256::digest(body).to_vec();
    let revision = root
        .get("__nodesSaveGeneration")
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| hex_lower(&digest));
    let head = RelationshipGraphHead {
        revision,
        digest_sha256: digest,
        player_count: players.len().try_into().unwrap_or(u32::MAX),
        affiliation_count: affiliations.len().try_into().unwrap_or(u32::MAX),
        edge_count: edges.len().try_into().unwrap_or(u32::MAX),
        generated_at_utc_ms: utc_now_ms(),
    };
    if players.is_empty() && !residents.is_empty() {
        bail!("no_valid_resident_identity");
    }
    Ok(RelationshipGraph {
        head,
        players,
        affiliations,
        edges,
        compatibility_tabs,
    })
}

fn object_field<'a>(root: &'a Map<String, Value>, name: &str) -> Result<&'a Map<String, Value>> {
    root.get(name)
        .and_then(Value::as_object)
        .with_context(|| format!("{name}_not_object"))
}

fn group_id(prefix: &str, value: &Value) -> Option<String> {
    let uuid = Uuid::parse_str(value.get("uuid")?.as_str()?.trim()).ok()?;
    Some(format!(
        "{prefix}:{}",
        uuid.hyphenated().to_string().to_lowercase()
    ))
}

fn nonempty_string(value: Option<&Value>) -> Option<&str> {
    value?
        .as_str()
        .map(str::trim)
        .filter(|value| !value.is_empty())
}

fn string_array(value: Option<&Value>) -> Vec<&str> {
    value
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect()
}

fn color_rgb(value: Option<&Value>) -> Option<u32> {
    let values = value?.as_array()?;
    if values.len() != 3 {
        return None;
    }
    let r = u32::try_from(values[0].as_u64()?).ok()?.min(255);
    let g = u32::try_from(values[1].as_u64()?).ok()?.min(255);
    let b = u32::try_from(values[2].as_u64()?).ok()?.min(255);
    Some((r << 16) | (g << 8) | b)
}

fn collect_edges(
    groups: &Map<String, Value>,
    ids: &BTreeMap<String, String>,
    edges: &mut BTreeSet<(String, String, i32)>,
) {
    for (name, value) in groups {
        let Some(from) = ids.get(name) else {
            continue;
        };
        for (field, relation) in [
            ("allies", AffiliationRelationKind::Ally),
            ("enemies", AffiliationRelationKind::Hostile),
        ] {
            for target in string_array(value.get(field)) {
                if let Some(to) = ids.get(target) {
                    edges.insert((from.clone(), to.clone(), relation as i32));
                }
            }
        }
    }
}

fn hex_lower(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_directory_relations_and_duplicate_names_by_uuid() {
        let body = br#"{
          "__nodesSaveGeneration":"rev-1",
          "residents":{
            "00000000-0000-0000-0000-000000000001":{"name":"DuplicatePlayer"},
            "00000000-0000-0000-0000-000000000002":{"name":"DuplicatePlayer","town":"AlphaTown","nation":"ExampleNation"}
          },
          "towns":{
            "AlphaTown":{"uuid":"10000000-0000-0000-0000-000000000001","color":[1,2,3],"allies":[],"enemies":["BetaTown"]},
            "BetaTown":{"uuid":"10000000-0000-0000-0000-000000000002","allies":[],"enemies":["AlphaTown"]}
          },
          "nations":{
            "ExampleNation":{"uuid":"20000000-0000-0000-0000-000000000001","towns":["AlphaTown"],"allies":[],"enemies":[]}
          }
        }"#;
        let graph = parse_nodes_towns(body).unwrap();
        assert_eq!(graph.players.len(), 2);
        assert_eq!(graph.head.revision, "rev-1");
        assert_eq!(graph.edges.len(), 2);
        let affiliated = graph
            .players
            .iter()
            .find(|player| player.player_id == "00000000-0000-0000-0000-000000000002")
            .unwrap();
        assert_eq!(affiliated.affiliation_ids.len(), 2);
        assert_eq!(
            affiliated
                .compatibility_tab_entry
                .as_ref()
                .unwrap()
                .display_name
                .as_deref(),
            Some("[AlphaTown] DuplicatePlayer")
        );
    }

    #[test]
    fn enriches_only_online_entries() {
        let graph = parse_nodes_towns(br#"{"residents":{"00000000-0000-0000-0000-000000000003":{"name":"Player","town":"Town"}},"towns":{"Town":{"uuid":"10000000-0000-0000-0000-000000000001","color":[10,20,30]}},"nations":{}}"#).unwrap();
        let mut snapshot = Snapshot::default();
        snapshot.tab_players.insert(
            "00000000-0000-0000-0000-000000000003".to_owned(),
            crate::model::TabRecord {
                uuid: "00000000-0000-0000-0000-000000000003".to_owned(),
                name: "Player".to_owned(),
                display_name: None,
                scoreboard_prefix: None,
                scoreboard_color_rgb: None,
            },
        );
        graph.enrich_online_snapshot(&mut snapshot);
        assert_eq!(snapshot.tab_players.len(), 1);
        assert_eq!(
            snapshot
                .tab_players
                .values()
                .next()
                .unwrap()
                .display_name
                .as_deref(),
            Some("[Town] Player")
        );
    }
}
