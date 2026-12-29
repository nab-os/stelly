//! Editing and drafting the server's sets: an edit made against the
//! revision the set was read at, a set changed meanwhile answering with
//! itself as it is now, and a set's draft, a job that runs on the server
//! and is followed until it is done. Reading and listing sets is with the
//! rest, in `remote`.

use super::remote::{NoRoute, Remote, REQUEST_TIMEOUT};
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use stelly_core::api::{FixRequest, Fixes, SetEditRequest, SetRenders};
use stelly_core::sets::SetDoc;

/// What the server made of an edit.
#[derive(Clone, Debug, PartialEq)]
pub enum Edited {
    /// Made: the set as it is now, a revision on.
    Done(SetDoc),
    /// Refused, the set having changed since it was read: as it is now.
    Stale(SetDoc),
}

impl Edited {
    /// The set as edited, or an error saying it changed elsewhere, for an
    /// edit that has nothing to reload.
    pub fn done(self) -> Result<SetDoc> {
        match self {
            Edited::Done(doc) => Ok(doc),
            Edited::Stale(_) => anyhow::bail!("the set changed elsewhere; try again"),
        }
    }
}

/// How far a set's draft has got.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DraftState {
    #[default]
    Running,
    Done,
    /// Stopped by a newer edit or draft, or by asking, or the set moved on.
    Cancelled,
    Failed,
}

/// A set's draft, as `GET /api/sets/{id}/draft` says.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct DraftStatus {
    pub state: DraftState,
    /// 0..1.
    pub progress: f32,
    /// The set as drafted, once it is done.
    pub doc: Option<SetDoc>,
    /// What the server could not follow, such as a vibe it cannot hear.
    pub said: Option<String>,
}

#[derive(Serialize)]
struct DraftRequest {
    revision: u64,
}

impl Remote {
    /// Make one edit to a set read at `request.revision`. An older revision
    /// than the server's is refused with the set as it is now, nothing merged.
    pub async fn edit_set(&self, id: i64, request: &SetEditRequest) -> Result<Edited> {
        let path = format!("/api/sets/{id}/edit");
        let started = crate::timings::clock();
        let sent = self
            .http
            .post(self.url(&path))
            .bearer_auth(&self.token)
            .json(request)
            .timeout(REQUEST_TIMEOUT)
            .send()
            .await;
        let status = sent.as_ref().ok().map(|response| response.status().as_u16());
        crate::timings::http("POST", &path, status, started, 0);
        let response = sent.with_context(|| format!("POST {}", self.url(&path)))?;
        if response.status() == reqwest::StatusCode::CONFLICT {
            return Ok(Edited::Stale(response.json().await?));
        }
        Ok(Edited::Done(Self::check(response).await?.json().await?))
    }

    /// Have the server draft the set as it is at `revision`; follow it with
    /// `set_draft_status`. A newer edit or draft stops it. An older
    /// revision than the server's is not drafted: the set as it is now.
    pub async fn set_draft(&self, id: i64, revision: u64) -> Result<Option<SetDoc>> {
        let path = format!("/api/sets/{id}/draft");
        let started = crate::timings::clock();
        let sent = self
            .http
            .post(self.url(&path))
            .bearer_auth(&self.token)
            .json(&DraftRequest { revision })
            .timeout(REQUEST_TIMEOUT)
            .send()
            .await;
        let status = sent.as_ref().ok().map(|response| response.status().as_u16());
        crate::timings::http("POST", &path, status, started, 0);
        let response = sent.with_context(|| format!("POST {}", self.url(&path)))?;
        if response.status() == reqwest::StatusCode::CONFLICT {
            return Ok(Some(response.json().await?));
        }
        Self::check(response).await?;
        Ok(None)
    }

    /// What would fix a place of the set as it is at `request.revision`; the
    /// set as it is now when that is older than the server's. None from a server
    /// older than fixes.
    pub async fn set_fixes(&self, id: i64, request: &FixRequest) -> Result<Option<Result<Fixes, SetDoc>>> {
        let sent = self.http.post(self.url(&format!("/api/sets/{id}/fixes"))).bearer_auth(&self.token).json(request).timeout(REQUEST_TIMEOUT).send().await?;
        if sent.status() == reqwest::StatusCode::CONFLICT {
            return Ok(Some(Err(sent.json().await?)));
        }
        match Self::check(sent).await {
            Ok(found) => Ok(Some(Ok(found.json().await?))),
            Err(err) if err.downcast_ref::<NoRoute>().is_some() => Ok(None),
            Err(err) => Err(err),
        }
    }

    /// Notes that the set was opened: the renders of sets nobody opens go
    /// first.
    pub async fn set_opened(&self, id: i64) -> Result<()> {
        let _: serde_json::Value = self.post(&format!("/api/sets/{id}/opened"), &serde_json::json!({})).await?;
        Ok(())
    }

    pub async fn set_draft_status(&self, id: i64) -> Result<DraftStatus> {
        self.get(&format!("/api/sets/{id}/draft")).await
    }

    /// One set's summary, as the sets list shows it.
    pub async fn set_summary(&self, id: i64) -> Result<stelly_core::api::SetSummary> {
        self.get(&format!("/api/sets/{id}/summary")).await
    }

    /// How close the set's tracks, or `tracks` if given, sound to its vibe.
    pub async fn set_vibe(&self, id: i64, tracks: Option<&[i64]>) -> Result<stelly_core::api::SetVibe> {
        let mut path = format!("/api/sets/{id}/vibe");
        if let Some(tracks) = tracks {
            let joined: Vec<String> = tracks.iter().map(i64::to_string).collect();
            path.push_str(&format!("?tracks={}", joined.join(",")));
        }
        self.get(&path).await
    }

    /// The styles a build of the set would keep to, and what says so.
    pub async fn set_styles(&self, id: i64) -> Result<stelly_core::styles::SetStyles> {
        self.get(&format!("/api/sets/{id}/styles")).await
    }

    /// The set's runs as the server renders them; `None` from a server too
    /// old to say (no such route). A set the server does not know is an error.
    pub async fn set_renders(&self, id: i64) -> Result<Option<SetRenders>> {
        match self.get(&format!("/api/sets/{id}/renders")).await {
            Ok(renders) => Ok(Some(renders)),
            Err(err) if err.downcast_ref::<NoRoute>().is_some() => Ok(None),
            Err(err) => Err(err),
        }
    }

    /// Stop the set's draft, if one runs.
    pub async fn set_draft_cancel(&self, id: i64) -> Result<()> {
        let path = format!("/api/sets/{id}/draft");
        self.exchange("DELETE", &path, self.http.delete(self.url(&path)).timeout(REQUEST_TIMEOUT)).await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    /// A server that answers one request with `status` and `body`, and
    /// hands over what it was asked.
    async fn answering(status: &'static str, body: String) -> (String, tokio::task::JoinHandle<String>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let asked = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = vec![0u8; 8192];
            let read = socket.read(&mut request).await.unwrap();
            let answer = format!("HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len());
            socket.write_all(answer.as_bytes()).await.unwrap();
            String::from_utf8_lossy(&request[..read]).into_owned()
        });
        (base, asked)
    }

    fn request() -> SetEditRequest {
        SetEditRequest { revision: 3, edit: stelly_core::sets::SetEdit::CrateOnly { on: true } }
    }

    fn set(revision: u64) -> SetDoc {
        SetDoc { id: 7, name: "Saturday".into(), revision, ..SetDoc::default() }
    }

    #[tokio::test]
    async fn a_sets_summary_is_asked_of_its_own() {
        let body = r#"{"id":7,"name":"Saturday","tracks":3,"risky":1,"accepted":2,"over_by":5}"#;
        let (base, asked) = answering("200 OK", body.to_string()).await;
        let summary = Remote::new(base, "token").set_summary(7).await.unwrap();
        assert_eq!((summary.id, summary.risky, summary.accepted, summary.over_by), (7, 1, 2, Some(5)));
        assert!(asked.await.unwrap().starts_with("GET /api/sets/7/summary "));
    }

    #[tokio::test]
    async fn a_sets_vibe_is_asked_of_the_tracks_named() {
        let (base, asked) = answering("200 OK", r#"{"closeness":{"4":0.8}}"#.to_string()).await;
        let vibe = Remote::new(base, "token").set_vibe(7, Some(&[4, 5])).await.unwrap();
        assert_eq!(vibe.closeness.get(&4), Some(&0.8));
        assert!(asked.await.unwrap().starts_with("GET /api/sets/7/vibe?tracks=4,5 "));
    }

    #[tokio::test]
    async fn an_edit_is_sent_with_its_revision() {
        let (base, asked) = answering("200 OK", serde_json::to_string(&set(4)).unwrap()).await;
        let edited = Remote::new(base, "token").edit_set(7, &request()).await.unwrap();
        assert_eq!(edited, Edited::Done(set(4)));
        let asked = asked.await.unwrap();
        assert!(asked.starts_with("POST /api/sets/7/edit "));
        assert!(asked.contains(r#"{"revision":3,"edit":{"edit":"crate-only","on":true}}"#), "{asked}");
    }

    #[tokio::test]
    async fn a_stale_edit_answers_with_the_set_as_it_is() {
        let (base, _) = answering("409 Conflict", serde_json::to_string(&set(9)).unwrap()).await;
        let edited = Remote::new(base, "token").edit_set(7, &request()).await.unwrap();
        assert_eq!(edited, Edited::Stale(set(9)));
    }

    #[tokio::test]
    async fn a_stale_draft_answers_with_the_set_as_it_is() {
        let (base, asked) = answering("409 Conflict", serde_json::to_string(&set(9)).unwrap()).await;
        assert_eq!(Remote::new(base, "token").set_draft(7, 3).await.unwrap(), Some(set(9)));
        assert!(asked.await.unwrap().starts_with("POST /api/sets/7/draft "));
        let (base, _) = answering("202 Accepted", r#"{"job":4}"#.to_string()).await;
        assert_eq!(Remote::new(base, "token").set_draft(7, 3).await.unwrap(), None);
    }

    #[test]
    fn an_edit_with_nothing_to_reload_reads_a_stale_one_as_an_error() {
        assert_eq!(Edited::Done(set(4)).done().unwrap(), set(4));
        assert!(Edited::Stale(set(9)).done().is_err());
    }

    #[test]
    fn a_draft_reads_how_far_it_got() {
        let status: DraftStatus = serde_json::from_str(r#"{"state":"running","progress":0.4}"#).unwrap();
        assert_eq!((status.state, status.progress, status.doc), (DraftState::Running, 0.4, None));
        let status: DraftStatus = serde_json::from_str(r#"{"state":"done","progress":1.0,"doc":{"id":7,"name":"Saturday","revision":2}}"#).unwrap();
        assert_eq!(status.doc.map(|doc| doc.revision), Some(2));
        let status: DraftStatus = serde_json::from_str(r#"{"state":"done","progress":1.0,"said":"vibe not available on this server"}"#).unwrap();
        assert_eq!(status.said.as_deref(), Some("vibe not available on this server"));
    }

    #[tokio::test]
    async fn a_sets_runs_are_asked_of_its_own_and_an_old_server_says_none() {
        let body = r#"{"revision":4,"runs":[{"tracks":[1,2],"starts":[0.0,200.0],"from":0.0,"to":400.0,"key":"k","render":{"key":"k","stream":"/api/mix/render/k/stream/s","seconds":500.0,"rendered":500.0,"done":true,"failed":null,"tracks":[]}},{"tracks":[3],"starts":[400.0],"from":400.0,"to":640.0}]}"#;
        let (base, asked) = answering("200 OK", body.to_string()).await;
        let renders = Remote::new(base, "token").set_renders(7).await.unwrap().unwrap();
        assert_eq!((renders.revision, renders.runs.len()), (4, 2));
        assert!(renders.runs[0].render.as_ref().is_some_and(|render| render.done));
        assert_eq!(renders.runs[1].render, None);
        assert!(asked.await.unwrap().starts_with("GET /api/sets/7/renders "));
        // An old server has no such route: axum's empty 404.
        let (base, _) = answering("404 Not Found", String::new()).await;
        assert_eq!(Remote::new(base, "token").set_renders(7).await.unwrap(), None);
        // A handler's own 404 says what it did not find: that is an error.
        let (base, _) = answering("404 Not Found", r#"{"error":"no such set"}"#.to_string()).await;
        assert!(Remote::new(base, "token").set_renders(7).await.is_err());
    }
}
