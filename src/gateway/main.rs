use axum::{
    Router,
    body::Body,
    extract::{Multipart, Path, State},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use log::{debug, error, info};
use reqwest::Client;
use std::sync::Arc;
use tokio::sync::RwLock;
use uuid::Uuid;

#[derive(Clone)]
struct GatewayState {
    nodes: Vec<String>, // data node base URLs
    client: Client,
    rf: usize,
}

use common::UploadResp;

#[tokio::main]
async fn main() {
    env_logger::init();

    let nodes = vec![
        "http://node1:8081".to_string(),
        "http://node2:8081".to_string(),
        "http://node3:8081".to_string(),
    ];
    let state = Arc::new(RwLock::new(GatewayState {
        nodes,
        client: Client::new(),
        rf: 3,
    }));

    let app = Router::new()
        .route("/objects", post(upload))
        .route("/objects/:id", get(download))
        .with_state(state);

    info!("Gateway on 0.0.0.0:8080");
    let listener = tokio::net::TcpListener::bind("0.0.0.0:8080").await.unwrap();
    axum::serve(listener, app).await.unwrap();
}

async fn upload(State(state): State<Arc<RwLock<GatewayState>>>, mut m: Multipart) -> Response {
    // we expect the file in a field named "file"
    let field = match m.next_field().await {
        Ok(Some(f)) => f,
        _ => {
            error!("missing file field");
            return (axum::http::StatusCode::BAD_REQUEST, "missing file field").into_response();
        }
    };
    let data = match field.bytes().await {
        Ok(b) => b,
        Err(error) => {
            error!("failed to read bytes: {}", error);
            return (axum::http::StatusCode::BAD_REQUEST, "failed to read bytes").into_response();
        }
    };
    let id = Uuid::new_v4().to_string();

    let st = state.read().await;
    let selected = st.nodes[..st.rf.min(st.nodes.len())].to_vec();
    let client = st.client.clone();

    use futures::future::join_all;

    let selected_len = selected.len();
    // simple write to all replicas in parallel
    let futs = selected.into_iter().map(|node| {
        let client = client.clone();
        let url = format!("{}/internal/objects/{}", node, id);
        let bytes = data.clone();
        async move {
            let resp = client.put(&url).body(bytes).send().await;
            debug!("upload to {}: {:?}", node, resp);
            resp.map(|r| r.status().is_success()).unwrap_or(false)
        }
    });

    let results = join_all(futs).await;
    let successes = results.into_iter().filter(|&b| b).count();

    let w_quorum = 2usize.min(selected_len); // configurable
    if successes >= w_quorum {
        info!("uploaded object {}", id);
        let resp = UploadResp { id: id.clone() };
        (
            axum::http::StatusCode::CREATED,
            serde_json::to_string(&resp).unwrap(),
        )
            .into_response()
    } else {
        error!("replication failed");
        (
            axum::http::StatusCode::INTERNAL_SERVER_ERROR,
            "replication failed",
        )
            .into_response()
    }
}

async fn download(
    Path(id): Path<String>,
    State(state): State<Arc<RwLock<GatewayState>>>,
) -> Response {
    let st = state.read().await;
    let nodes = st.nodes.clone();
    let client = st.client.clone();
    drop(st);

    use futures::future::join_all;
    let futs = nodes.into_iter().map(|node| {
        let client = client.clone();
        let id = id.clone();
        async move {
            let url = format!("{}/internal/objects/{}", node, id);
            match client.get(&url).send().await {
                Ok(resp) => {
                    if resp.status().is_success() {
                        resp.bytes().await.map_err(|e| {
                            error!("failed to read bytes from {}: {}", node, e);
                            axum::http::StatusCode::INTERNAL_SERVER_ERROR
                        })
                    } else {
                        Err(resp.status())
                    }
                }
                Err(e) => {
                    error!("failed to download from {}: {}", node, e);
                    Err(axum::http::StatusCode::INTERNAL_SERVER_ERROR)
                }
            }
        }
    });

    let results = join_all(futs).await;
    for maybe in results.into_iter().filter(|r| r.is_ok()) {
        if let Ok(bytes) = maybe {
            info!("downloaded object {}", id);
            return Response::builder()
                .status(200)
                .body(Body::from(bytes))
                .unwrap();
        }
    }

    error!("object {} not found", id);

    // not found anywhere
    Response::builder()
        .status(404)
        .body(Body::from("not found"))
        .unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::extract::FromRequest;
    use rstest::{fixture, rstest};
    use wiremock::{Mock, MockServer, ResponseTemplate, matchers::method};

    #[fixture]
    async fn mock_nodes(#[default(3)] n_nodes: usize) -> Vec<MockServer> {
        let mut nodes = Vec::with_capacity(n_nodes);
        for _ in 0..n_nodes {
            let server = MockServer::start().await;
            nodes.push(server);
        }
        nodes
    }

    #[fixture]
    async fn gateway_state(
        #[future] mock_nodes: Vec<MockServer>,
    ) -> (Arc<RwLock<GatewayState>>, Vec<MockServer>) {
        let mock_nodes = mock_nodes.await;
        let nodes: Vec<_> = mock_nodes.iter().map(|s| s.uri().to_string()).collect();
        let rf = nodes.len();
        (
            Arc::new(RwLock::new(GatewayState {
                nodes,
                client: Client::new(),
                rf: 3usize.min(rf),
            })),
            mock_nodes,
        )
    }

    #[rstest]
    #[tokio::test]
    async fn test_successful_upload(
        #[future] gateway_state: (Arc<RwLock<GatewayState>>, Vec<MockServer>),
    ) {
        let (state, nodes) = gateway_state.await;

        for s in &nodes {
            Mock::given(method("PUT"))
                .respond_with(ResponseTemplate::new(200))
                .expect(1)
                .mount(s)
                .await;
        }

        let boundary = "boundary";
        let body = format!(
            "--{boundary}\r\n\
             Content-Disposition: form-data; name=\"file\"; filename=\"test.txt\"\r\n\
             Content-Type: text/plain\r\n\
             \r\n\
             dummy content\r\n\
             --{boundary}--\r\n"
        );

        let req = axum::http::Request::builder()
            .header(
                "content-type",
                format!("multipart/form-data; boundary={boundary}"),
            )
            .body(Body::from(body))
            .unwrap();

        let multipart = Multipart::from_request(req, &()).await.unwrap();

        let response = upload(State(state), multipart).await;
        assert_eq!(response.status(), 201);
    }

    #[rstest]
    #[tokio::test]
    async fn test_successful_download(
        #[future] gateway_state: (Arc<RwLock<GatewayState>>, Vec<MockServer>),
    ) {
        let (state, nodes) = gateway_state.await;
        let object_id = "test-id";
        let expected_content = "some data";

        // Mock at least one node returning the object
        Mock::given(method("GET"))
            .and(wiremock::matchers::path(format!(
                "/internal/objects/{}",
                object_id
            )))
            .respond_with(ResponseTemplate::new(200).set_body_string(expected_content))
            .expect(1)
            .mount(&nodes[0])
            .await;

        // Other nodes can fail or return 404, download should still succeed if one succeeds
        for node in nodes.iter().skip(1) {
            Mock::given(method("GET"))
                .respond_with(ResponseTemplate::new(404))
                .mount(node)
                .await;
        }

        let response = download(Path(object_id.to_string()), State(state)).await;
        assert_eq!(response.status(), 200);

        let body_bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        assert_eq!(body_bytes, expected_content);
    }

    #[rstest]
    #[tokio::test]
    async fn test_unsuccessful_upload(
        #[future] gateway_state: (Arc<RwLock<GatewayState>>, Vec<MockServer>),
    ) {
        let (state, nodes) = gateway_state.await;

        // Mock nodes to return 500, so quorum (2) is not met
        for s in &nodes {
            Mock::given(method("PUT"))
                .respond_with(ResponseTemplate::new(500))
                .mount(s)
                .await;
        }

        let boundary = "boundary";
        let body = format!(
            "--{boundary}\r\n\
             Content-Disposition: form-data; name=\"file\"; filename=\"test.txt\"\r\n\
             Content-Type: text/plain\r\n\
             \r\n\
             dummy content\r\n\
             --{boundary}--\r\n"
        );

        let req = axum::http::Request::builder()
            .header(
                "content-type",
                format!("multipart/form-data; boundary={boundary}"),
            )
            .body(Body::from(body))
            .unwrap();

        let multipart = Multipart::from_request(req, &()).await.unwrap();

        let response = upload(State(state), multipart).await;
        assert_eq!(response.status(), 500);
    }

    #[rstest]
    #[tokio::test]
    async fn test_unsuccessful_download(
        #[future] gateway_state: (Arc<RwLock<GatewayState>>, Vec<MockServer>),
    ) {
        let (state, nodes) = gateway_state.await;
        let object_id = "non-existent-id";

        // All nodes return 404
        for node in &nodes {
            Mock::given(method("GET"))
                .respond_with(ResponseTemplate::new(404))
                .mount(node)
                .await;
        }

        let response = download(Path(object_id.to_string()), State(state)).await;
        assert_eq!(response.status(), 404);
    }
}
