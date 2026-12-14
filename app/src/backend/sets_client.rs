//! The server's sets, as Prep reads and edits one: the set itself, an edit
//! made against the revision it was read at, and its draft, a job that
//! runs on the server and is followed until it is done.

use super::remote::{Remote, REQUEST_TIMEOUT};
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use stelly_core::sets::{SetDoc, SetEdit};

/// What the server made of an edit.
#[derive(Clone, Debug, PartialEq)]
pub enum Edited {
    /// Made: the set as it is now, a revision on.
    Done(SetDoc),
    /// Refused, the set having changed since it was read: as it is now.
    Stale(SetDoc),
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
}

#[derive(Serialize)]
struct EditRequest<'a> {
    revision: u64,
    edit: &'a SetEdit,
}

#[derive(Serialize)]
struct DraftRequest {
    revision: u64,
}

impl Remote {
    /// One set, all of it.
    pub async fn set_doc(&self, id: i64) -> Result<SetDoc> {
        self.get(&format!("/api/sets/{id}")).await
    }

    /// Make one edit to a set read at `revision`. An older revision than the
    /// server's is refused with the set as it is now, nothing merged.
    pub async fn set_edit(&self, id: i64, revision: u64, edit: &SetEdit) -> Result<Edited> {
        let path = format!("/api/sets/{id}/edit");
        let started = crate::timings::clock();
        let sent = self
            .http
            .post(self.url(&path))
            .bearer_auth(&self.token)
            .json(&EditRequest { revision, edit })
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
    /// `set_draft_status`. A newer edit or draft stops it.
    pub async fn set_draft(&self, id: i64, revision: u64) -> Result<()> {
        let _: serde_json::Value = self.post(&format!("/api/sets/{id}/draft"), &DraftRequest { revision }).await?;
        Ok(())
    }

    pub async fn set_draft_status(&self, id: i64) -> Result<DraftStatus> {
        self.get(&format!("/api/sets/{id}/draft")).await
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

    fn set(revision: u64) -> SetDoc {
        SetDoc { id: 7, name: "Saturday".into(), revision, ..SetDoc::default() }
    }

    #[tokio::test]
    async fn an_edit_is_sent_with_its_revision() {
        let (base, asked) = answering("200 OK", serde_json::to_string(&set(4)).unwrap()).await;
        let edited = Remote::new(base, "token").set_edit(7, 3, &SetEdit::CrateOnly { on: true }).await.unwrap();
        assert_eq!(edited, Edited::Done(set(4)));
        let asked = asked.await.unwrap();
        assert!(asked.starts_with("POST /api/sets/7/edit "));
        assert!(asked.contains(r#"{"revision":3,"edit":{"edit":"crate-only","on":true}}"#), "{asked}");
    }

    #[tokio::test]
    async fn a_stale_edit_answers_with_the_set_as_it_is() {
        let (base, _) = answering("409 Conflict", serde_json::to_string(&set(9)).unwrap()).await;
        let edited = Remote::new(base, "token").set_edit(7, 3, &SetEdit::CrateOnly { on: true }).await.unwrap();
        assert_eq!(edited, Edited::Stale(set(9)));
    }

    #[test]
    fn a_draft_reads_how_far_it_got() {
        let status: DraftStatus = serde_json::from_str(r#"{"state":"running","progress":0.4}"#).unwrap();
        assert_eq!((status.state, status.progress, status.doc), (DraftState::Running, 0.4, None));
        let status: DraftStatus = serde_json::from_str(r#"{"state":"done","progress":1.0,"doc":{"id":7,"name":"Saturday","revision":2}}"#).unwrap();
        assert_eq!(status.doc.map(|doc| doc.revision), Some(2));
    }
}
