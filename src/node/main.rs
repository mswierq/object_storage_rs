use axum::{
    Router,
    body::Body,
    extract::{Path, State},
    response::IntoResponse,
    routing::{get, put},
};
use clap::Parser;
use log::{debug, error, info};
use std::{net::SocketAddr, path::PathBuf};

use common::PutResp;

#[derive(Clone)]
struct NodeState {
    storage_dir: String,
}

#[derive(Parser, Debug)]
#[command(author, version, about, long_about = None)]
struct Args {
    /// Port to listen on
    #[arg(short, long, default_value_t = 8081)]
    port: u16,
}

#[tokio::main]
async fn main() {
    env_logger::init();

    let args = Args::parse();

    // simple storage dir from env or current dir
    let storage_dir = std::env::var("STORAGE_DIR").unwrap_or("./data".into());
    tokio::fs::create_dir_all(&storage_dir).await.unwrap();

    let state = NodeState { storage_dir };

    let app = Router::new()
        .route("/internal/objects/:id", put(put_object))
        .route("/internal/objects/:id", get(get_object))
        .with_state(state);

    let addr = SocketAddr::from(([0, 0, 0, 0], args.port));
    info!("Data node listening on {}", addr);
    let listener = tokio::net::TcpListener::bind(addr).await.unwrap();
    axum::serve(listener, app).await.unwrap();
}

async fn put_object(
    Path(id): Path<String>,
    State(state): State<NodeState>,
    body: Body,
) -> impl IntoResponse {
    let path = PathBuf::from(&state.storage_dir).join(format!("{}.blob", id));
    // stream body to file
    let mut file = match tokio::fs::File::create(&path).await {
        Ok(f) => f,
        Err(e) => {
            error!("failed to create file: {}", e);
            return (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response();
        }
    };

    use futures::StreamExt;
    let mut stream = body.into_data_stream();
    while let Some(chunk) = stream.next().await {
        match chunk {
            Ok(bytes) => {
                if let Err(e) = tokio::io::AsyncWriteExt::write_all(&mut file, &bytes).await {
                    error!("failed to write to file: {}", e);
                    return (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string())
                        .into_response();
                }
                debug!("wrote {} bytes to file", bytes.len());
            }
            Err(e) => {
                error!("failed to read body: {}", e);
                return (axum::http::StatusCode::BAD_REQUEST, e.to_string()).into_response();
            }
        }
    }
    if let Err(e) = tokio::io::AsyncWriteExt::flush(&mut file).await {
        error!("failed to flush file: {}", e);
        return (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response();
    }

    let resp = PutResp { ok: true };
    (
        axum::http::StatusCode::OK,
        serde_json::to_string(&resp).unwrap(),
    )
        .into_response()
}

async fn get_object(Path(id): Path<String>, State(state): State<NodeState>) -> impl IntoResponse {
    let path = PathBuf::from(&state.storage_dir).join(format!("{}.blob", id));
    if !path.exists() {
        error!("file {} not found", path.display());
        return (axum::http::StatusCode::NOT_FOUND, "not found").into_response();
    }
    // stream file
    match tokio::fs::File::open(&path).await {
        Ok(f) => {
            info!("reading file {}", path.display());
            let stream = tokio_util::io::ReaderStream::new(f);
            Body::from_stream(stream).into_response()
        }
        Err(e) => {
            error!("failed to open file: {}", e);
            (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::to_bytes;
    use rstest::{fixture, rstest};
    use tempfile::tempdir;

    struct TestNodeState {
        state: NodeState,
        dir: tempfile::TempDir,
    }

    #[fixture]
    fn test_node_state() -> TestNodeState {
        let dir = tempdir().unwrap();
        let state = NodeState {
            storage_dir: dir.path().to_str().unwrap().to_string(),
        };
        TestNodeState { state, dir }
    }

    #[rstest]
    #[tokio::test]
    async fn test_put_object_success(test_node_state: TestNodeState) {
        let id = "test_put".to_string();
        let content = b"hello world";
        let body = Body::from(content.as_slice());

        let response = put_object(Path(id.clone()), State(test_node_state.state), body)
            .await
            .into_response();

        assert_eq!(response.status(), axum::http::StatusCode::OK);
        let body_bytes = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        assert_eq!(
            body_bytes,
            serde_json::to_string(&PutResp { ok: true }).unwrap()
        );

        // Verify file exists
        let path = test_node_state.dir.path().join(format!("{}.blob", id));
        assert!(path.exists());
        let saved_content = std::fs::read(path).unwrap();
        assert_eq!(saved_content, content);
    }

    #[rstest]
    #[tokio::test]
    async fn test_get_object_success(test_node_state: TestNodeState) {
        let id = "test_get".to_string();
        let content = b"get me";
        let path = test_node_state.dir.path().join(format!("{}.blob", id));
        std::fs::write(&path, content).unwrap();

        let response = get_object(Path(id), State(test_node_state.state))
            .await
            .into_response();

        assert_eq!(response.status(), axum::http::StatusCode::OK);
        let body_bytes = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        assert_eq!(body_bytes, content.as_slice());
    }

    #[rstest]
    #[tokio::test]
    async fn test_get_object_not_found(test_node_state: TestNodeState) {
        let id = "non_existent".to_string();
        let response = get_object(Path(id), State(test_node_state.state))
            .await
            .into_response();

        assert_eq!(response.status(), axum::http::StatusCode::NOT_FOUND);
        let body_bytes = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        assert_eq!(body_bytes, "not found");
    }

    #[tokio::test]
    async fn test_put_object_invalid_dir() {
        let state = NodeState {
            storage_dir: "/non/existent/path/that/should/fail".to_string(),
        };

        let id = "test_fail".to_string();
        let body = Body::from("some content");

        let response = put_object(Path(id), State(state), body)
            .await
            .into_response();

        assert_eq!(
            response.status(),
            axum::http::StatusCode::INTERNAL_SERVER_ERROR
        );
    }
}
