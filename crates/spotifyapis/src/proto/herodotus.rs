//! Resume points: where a listener stopped in an episode, and whether they finished it.

use anyhow::Result;

use crate::{Session, http};

const LIST_CURRENT_STATES: &str =
    "/herodotus/spotify.resumption.v1.CurrentStateService/ListCurrentStates";

/// Asks for a page of every item with a resume point. `filter` is a CEL expression over the
/// `CurrentState` as `cs`; empty reads them all.
#[derive(prost::Message)]
pub struct ListCurrentStatesRequest {
    #[prost(string, tag = "1")]
    pub user_id: String,
    #[prost(int32, tag = "2")]
    pub page_size: i32,
    #[prost(string, tag = "3")]
    pub page_token: String,
    #[prost(string, tag = "4")]
    pub filter: String,
}

/// One page of resume points, with the token of the next one when there is more.
#[derive(prost::Message)]
pub struct ListCurrentStatesResponse {
    #[prost(message, repeated, tag = "1")]
    pub current_states: Vec<CurrentState>,
    #[prost(string, tag = "2")]
    pub next_page_token: String,
}

/// The resume point revisions of one item, newest last.
#[derive(prost::Message)]
pub struct CurrentState {
    #[prost(string, tag = "1")]
    pub uri: String,
    #[prost(message, repeated, tag = "2")]
    pub resume_point_revisions: Vec<ResumePointRevision>,
}

#[derive(prost::Message)]
pub struct ResumePointRevision {
    #[prost(string, tag = "1")]
    pub resume_point_revision_id: String,
    #[prost(message, optional, tag = "2")]
    pub snapshot: Option<ResumePoint>,
    #[prost(message, optional, tag = "3")]
    pub create_time: Option<Timestamp>,
    #[prost(message, optional, tag = "4")]
    pub update_time: Option<Timestamp>,
}

/// What a listener's progress in an item is: a position, or one of the states with no position.
#[derive(prost::Message)]
pub struct ResumePoint {
    #[prost(string, tag = "1")]
    pub resume_point_id: String,
    #[prost(oneof = "Progress", tags = "2, 3, 4, 8, 9")]
    pub progress: Option<Progress>,
}

#[derive(Clone, PartialEq, prost::Oneof)]
pub enum Progress {
    #[prost(message, tag = "2")]
    Position(Duration),
    #[prost(message, tag = "3")]
    Started(Empty),
    #[prost(message, tag = "4")]
    Finished(Empty),
    #[prost(message, tag = "8")]
    MarkedAsFinished(Empty),
    #[prost(message, tag = "9")]
    UnmarkedAsFinished(Empty),
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct Duration {
    #[prost(int64, tag = "1")]
    pub seconds: i64,
    #[prost(int32, tag = "2")]
    pub nanos: i32,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct Timestamp {
    #[prost(int64, tag = "1")]
    pub seconds: i64,
    #[prost(int32, tag = "2")]
    pub nanos: i32,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct Empty {}

impl Session {
    /// Reads a page of the account's resume points.
    pub async fn resume_points(
        &self,
        request: &ListCurrentStatesRequest,
    ) -> Result<ListCurrentStatesResponse> {
        http::read_rpc(self, LIST_CURRENT_STATES, request).await
    }
}
