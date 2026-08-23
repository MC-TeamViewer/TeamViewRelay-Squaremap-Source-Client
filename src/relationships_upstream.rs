use std::time::Duration;

use reqwest::header::{ETAG, IF_MODIFIED_SINCE, IF_NONE_MATCH, LAST_MODIFIED};
use reqwest::{Client, StatusCode};
use url::Url;

use crate::political::{RelationshipGraph, parse_nodes_towns};

const MAX_BODY_BYTES: usize = 8 * 1024 * 1024;

#[derive(Debug)]
pub struct RelationshipPollError {
    pub code: String,
    pub detail: String,
}

impl RelationshipPollError {
    fn new(code: impl Into<String>, detail: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            detail: detail.into(),
        }
    }
}

pub enum RelationshipPollOutcome {
    Snapshot(RelationshipGraph),
    NotModified,
}

pub struct RelationshipsUpstreamClient {
    client: Client,
    url: Url,
    etag: Option<String>,
    last_modified: Option<String>,
    has_snapshot: bool,
}

impl RelationshipsUpstreamClient {
    pub fn new(url: Url) -> anyhow::Result<Self> {
        Ok(Self {
            client: Client::builder()
                .connect_timeout(Duration::from_secs(5))
                .timeout(Duration::from_secs(20))
                .user_agent(concat!(
                    "TeamViewRelay-Squaremap-Source/",
                    env!("CARGO_PKG_VERSION")
                ))
                .build()?,
            url,
            etag: None,
            last_modified: None,
            has_snapshot: false,
        })
    }

    pub async fn poll(&mut self) -> Result<RelationshipPollOutcome, RelationshipPollError> {
        let mut request = self.client.get(self.url.clone());
        if let Some(etag) = &self.etag {
            request = request.header(IF_NONE_MATCH, etag);
        }
        if let Some(last_modified) = &self.last_modified {
            request = request.header(IF_MODIFIED_SINCE, last_modified);
        }
        let mut response = request.send().await.map_err(|error| {
            RelationshipPollError::new(
                if error.is_timeout() {
                    "timeout"
                } else {
                    "network"
                },
                error.to_string(),
            )
        })?;
        if response.status() == StatusCode::NOT_MODIFIED {
            if !self.has_snapshot {
                return Err(RelationshipPollError::new(
                    "not_modified_before_snapshot",
                    "304 received before an initial snapshot",
                ));
            }
            self.update_headers(&response);
            return Ok(RelationshipPollOutcome::NotModified);
        }
        if !response.status().is_success() {
            return Err(RelationshipPollError::new(
                format!("http_status_{}", response.status().as_u16()),
                response.status().to_string(),
            ));
        }
        if response
            .content_length()
            .is_some_and(|length| length > MAX_BODY_BYTES as u64)
        {
            return Err(RelationshipPollError::new(
                "response_too_large",
                "relationship response exceeds 8 MiB",
            ));
        }
        let etag = header(&response, ETAG);
        let last_modified = header(&response, LAST_MODIFIED);
        let mut body = Vec::new();
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|error| RelationshipPollError::new("network", error.to_string()))?
        {
            if body.len().saturating_add(chunk.len()) > MAX_BODY_BYTES {
                return Err(RelationshipPollError::new(
                    "response_too_large",
                    "relationship response exceeds 8 MiB",
                ));
            }
            body.extend_from_slice(&chunk);
        }
        let graph = parse_nodes_towns(&body).map_err(|error| {
            RelationshipPollError::new("invalid_relationship_schema", error.to_string())
        })?;
        self.etag = etag;
        self.last_modified = last_modified;
        self.has_snapshot = true;
        Ok(RelationshipPollOutcome::Snapshot(graph))
    }

    fn update_headers(&mut self, response: &reqwest::Response) {
        if let Some(value) = header(response, ETAG) {
            self.etag = Some(value);
        }
        if let Some(value) = header(response, LAST_MODIFIED) {
            self.last_modified = Some(value);
        }
    }
}

fn header(response: &reqwest::Response, name: reqwest::header::HeaderName) -> Option<String> {
    response
        .headers()
        .get(name)
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned)
}
