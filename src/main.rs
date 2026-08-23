mod config;
mod history;
mod model;
mod political;
mod proto;
mod publisher;
mod relationships_upstream;
mod relay;
mod upstream;

use std::time::Duration;

use anyhow::Result;
use tokio::sync::mpsc;
use tokio::time::{Instant, MissedTickBehavior};
use tracing::{info, warn};
use tracing_subscriber::EnvFilter;

use crate::config::Config;
use crate::history::{HistoryStore, utc_now_ms};
use crate::publisher::{PublishAction, Publisher};
use crate::relationships_upstream::{
    RelationshipPollError, RelationshipPollOutcome, RelationshipsUpstreamClient,
};
use crate::relay::RelayEvent;
use crate::upstream::{PollError, PollOutcome, UpstreamClient};

enum PollEvent {
    Success(PollOutcome),
    Failed(PollError),
}

enum RelationshipEvent {
    Success(RelationshipPollOutcome),
    Failed(RelationshipPollError),
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .init();

    let config = Config::load()?;
    let mut history = HistoryStore::load(&config)?;
    let source_id = config.source_id.hyphenated().to_string();
    info!(
        %source_id,
        relay = %config.relay_url,
        source = %config.source_url,
        relationships = ?config.relationships_url,
        normalize_dimensions = config.normalize_dimensions,
        "Squaremap source client starting"
    );

    let (poll_tx, mut poll_rx) = mpsc::channel(4);
    let upstream_config = config.clone();
    let poll_task = tokio::spawn(async move {
        let mut upstream = match UpstreamClient::new(
            upstream_config.source_url.clone(),
            upstream_config.normalize_dimensions,
            upstream_config.source_cookie_file.clone(),
            upstream_config.source_user_agent.clone(),
            upstream_config.source_referer.clone(),
        ) {
            Ok(client) => client,
            Err(error) => {
                warn!(%error, "Failed to initialize upstream HTTP client");
                return;
            }
        };
        let mut interval = tokio::time::interval(upstream_config.poll_interval);
        interval.set_missed_tick_behavior(MissedTickBehavior::Skip);
        interval.tick().await;
        loop {
            let event = match upstream.poll().await {
                Ok(outcome) => PollEvent::Success(outcome),
                Err(error) => PollEvent::Failed(error),
            };
            if poll_tx.send(event).await.is_err() {
                return;
            }
            interval.tick().await;
        }
    });

    let (relationships_tx, mut relationships_rx) = mpsc::channel(2);
    let relationships_task = config.relationships_url.clone().map(|url| {
        let interval_duration = config.relationships_poll_interval;
        tokio::spawn(async move {
            let mut upstream = match RelationshipsUpstreamClient::new(url) {
                Ok(client) => client,
                Err(error) => {
                    warn!(%error, "Failed to initialize relationships HTTP client");
                    return;
                }
            };
            let mut interval = tokio::time::interval(interval_duration);
            interval.set_missed_tick_behavior(MissedTickBehavior::Skip);
            interval.tick().await;
            loop {
                let event = match upstream.poll().await {
                    Ok(outcome) => RelationshipEvent::Success(outcome),
                    Err(error) => RelationshipEvent::Failed(error),
                };
                if relationships_tx.send(event).await.is_err() {
                    return;
                }
                interval.tick().await;
            }
        })
    });

    let (relay_tx, relay_rx) = mpsc::unbounded_channel();
    let (event_tx, mut event_rx) = mpsc::unbounded_channel();
    let relay_config = config.clone();
    let relay_task = tokio::spawn(relay::run(relay_config, relay_rx, event_tx));
    let mut publisher = Publisher::new(config.failure_grace);
    let mut replace_supported = false;
    let mut history_supported = false;
    let mut relationships_supported = false;
    let mut relay_connected = false;
    let mut relationship_graph = None;
    let mut relationship_last_success = None;
    let mut latest_squaremap_snapshot = None;
    let mut maintenance = tokio::time::interval(Duration::from_secs(60));
    maintenance.set_missed_tick_behavior(MissedTickBehavior::Skip);
    maintenance.tick().await;

    loop {
        tokio::select! {
            event = event_rx.recv() => {
                let Some(event) = event else {
                    break;
                };
                match event {
                    RelayEvent::Connected {
                        replace_supported: supported,
                        history_supported: supports_history,
                        relationships_supported: supports_relationships,
                    } => {
                        relay_connected = true;
                        replace_supported = supported;
                        history_supported = supports_history;
                        relationships_supported = supports_relationships;
                        send_actions(
                            &relay_tx,
                            &source_id,
                            publisher.relay_connected(),
                            replace_supported,
                        );
                        if history_supported {
                            let _ = relay_tx.send(relay::history_full_packet(
                                &source_id,
                                history.snapshot(),
                            ));
                        }
                        if relationships_supported {
                            if let Some(graph) = &relationship_graph {
                                let _ = relay_tx.send(relay::relationship_status_packet(
                                    &config,
                                    crate::proto::DatasetHealth::Healthy,
                                    None,
                                    None,
                                ));
                                for packet in relay::relationship_snapshot_packets(&config, graph) {
                                    let _ = relay_tx.send(packet);
                                }
                            } else {
                                let _ = relay_tx.send(relay::relationship_status_packet(
                                    &config,
                                    crate::proto::DatasetHealth::Starting,
                                    None,
                                    None,
                                ));
                            }
                        }
                    }
                    RelayEvent::Disconnected => {
                        relay_connected = false;
                        history_supported = false;
                        relationships_supported = false;
                        publisher.relay_disconnected();
                    }
                }
            }
            event = poll_rx.recv() => {
                let Some(event) = event else {
                    break;
                };
                let actions = match event {
                    PollEvent::Success(PollOutcome::Snapshot(mut snapshot)) => {
                        if snapshot.skipped_entries > 0 {
                            warn!(skipped = snapshot.skipped_entries, "Skipped invalid upstream player entries");
                        }
                        latest_squaremap_snapshot = Some(snapshot.clone());
                        if let Some(graph) = &relationship_graph {
                            graph.enrich_online_snapshot(&mut snapshot);
                        }
                        let history_delta = history.observe_snapshot(&snapshot, utc_now_ms());
                        if !history_delta.is_empty() {
                            history.flush_urgent()?;
                            if relay_connected && history_supported {
                                let _ = relay_tx.send(relay::history_patch_packet(
                                    &source_id,
                                    history_delta,
                                ));
                            }
                        }
                        publisher.upstream_succeeded(Some(snapshot))
                    }
                    PollEvent::Success(PollOutcome::NotModified) => {
                        history.confirm_not_modified(utc_now_ms());
                        publisher.upstream_succeeded(None)
                    }
                    PollEvent::Failed(error) => {
                        warn!(code = error.code, detail = %error.detail, "Squaremap upstream poll failed");
                        publisher.upstream_failed(&error.code, Instant::now())
                    }
                };
                send_actions(&relay_tx, &source_id, actions, replace_supported);
            }
            event = relationships_rx.recv(), if config.relationships_url.is_some() => {
                let Some(event) = event else {
                    continue;
                };
                match event {
                    RelationshipEvent::Success(RelationshipPollOutcome::Snapshot(graph)) => {
                        info!(
                            revision = %graph.head.revision,
                            players = graph.players.len(),
                            affiliations = graph.affiliations.len(),
                            edges = graph.edges.len(),
                            "Relationship directory refreshed"
                        );
                        relationship_last_success = Some(Instant::now());
                        relationship_graph = Some(graph);
                        if let Some(mut snapshot) = latest_squaremap_snapshot.clone() {
                            relationship_graph.as_ref().unwrap().enrich_online_snapshot(&mut snapshot);
                            send_actions(
                                &relay_tx,
                                &source_id,
                                publisher.upstream_succeeded(Some(snapshot)),
                                replace_supported,
                            );
                        }
                        if relay_connected && relationships_supported {
                            let _ = relay_tx.send(relay::relationship_status_packet(
                                &config,
                                crate::proto::DatasetHealth::Healthy,
                                None,
                                None,
                            ));
                            for packet in relay::relationship_snapshot_packets(
                                &config,
                                relationship_graph.as_ref().unwrap(),
                            ) {
                                let _ = relay_tx.send(packet);
                            }
                        }
                    }
                    RelationshipEvent::Success(RelationshipPollOutcome::NotModified) => {
                        relationship_last_success = Some(Instant::now());
                        if relay_connected && relationships_supported {
                            let _ = relay_tx.send(relay::relationship_status_packet(
                                &config,
                                crate::proto::DatasetHealth::Healthy,
                                None,
                                None,
                            ));
                        }
                    }
                    RelationshipEvent::Failed(error) => {
                        warn!(code = error.code, detail = %error.detail, "Relationship upstream poll failed");
                        let unavailable = relationship_last_success.is_none_or(|last| {
                            Instant::now().saturating_duration_since(last)
                                >= Duration::from_secs(config.relationships_stale_after_secs.into())
                        });
                        if relay_connected && relationships_supported {
                            let _ = relay_tx.send(relay::relationship_status_packet(
                                &config,
                                if unavailable {
                                    crate::proto::DatasetHealth::Unavailable
                                } else {
                                    crate::proto::DatasetHealth::Degraded
                                },
                                Some(error.code),
                                Some(error.detail),
                            ));
                        }
                    }
                }
            }
            _ = maintenance.tick() => {
                let history_delta = history.maintenance(utc_now_ms())?;
                if !history_delta.is_empty() {
                    history.flush_urgent()?;
                    if relay_connected && history_supported {
                        let _ = relay_tx.send(relay::history_patch_packet(
                            &source_id,
                            history_delta,
                        ));
                    }
                }
            }
            result = tokio::signal::ctrl_c() => {
                result?;
                info!("Shutdown requested");
                break;
            }
        }
    }

    poll_task.abort();
    if let Some(task) = relationships_task {
        task.abort();
    }
    drop(relay_tx);
    relay_task.abort();
    history.flush_urgent()?;
    Ok(())
}

fn send_actions(
    relay_tx: &mpsc::UnboundedSender<Vec<u8>>,
    source_id: &str,
    actions: Vec<PublishAction>,
    replace_supported: bool,
) {
    for action in actions {
        for packet in relay::action_packets(source_id, action, replace_supported) {
            if relay_tx.send(packet).is_err() {
                return;
            }
        }
    }
}
