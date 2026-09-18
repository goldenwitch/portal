#![forbid(unsafe_code)]

use std::{convert::Infallible, error::Error, net::SocketAddr, sync::Arc};

use bytes::Bytes;
use http::{header::CONTENT_TYPE, Method, Response, StatusCode};
use http_body_util::{BodyExt, Full, Limited};
use hyper::{body::Incoming, server::conn::http1, service::service_fn, Request};
use hyper_util::rt::TokioIo;
use portal::{
    Board, BoardEndpoint, BoardEndpointSnapshot, BoardError, BoardPacket, MAX_PACKET_BYTES,
};
use tokio::{net::TcpListener, sync::Mutex};

const BOARD_PATH_PREFIX: &str = "/board/v1/endpoint/";

pub type ServerError = Box<dyn Error + Send + Sync>;

pub async fn run<B>(listen: SocketAddr, board: B) -> Result<(), ServerError>
where
    B: Board,
{
    let listener = TcpListener::bind(listen).await?;
    println!("portal board listening on {listen}");
    serve(listener, board).await
}

async fn serve<B>(listener: TcpListener, board: B) -> Result<(), ServerError>
where
    B: Board,
{
    let state = Arc::new(Mutex::new(board));
    loop {
        let (stream, peer) = listener.accept().await?;
        let state = state.clone();
        tokio::spawn(async move {
            let service = service_fn(move |request| handle_request(request, state.clone()));
            if let Err(error) = http1::Builder::new()
                .serve_connection(TokioIo::new(stream), service)
                .await
            {
                eprintln!("board HTTP connection from {peer} failed: {error}");
            }
        });
    }
}

async fn handle_request<B>(
    request: Request<Incoming>,
    state: Arc<Mutex<B>>,
) -> Result<Response<Full<Bytes>>, Infallible>
where
    B: Board,
{
    if request.method() != Method::POST {
        return Ok(response(StatusCode::METHOD_NOT_ALLOWED, None));
    }

    let Some(suffix) = request.uri().path().strip_prefix(BOARD_PATH_PREFIX) else {
        return Ok(response(StatusCode::BAD_REQUEST, None));
    };
    let Some((index_text, operation)) = suffix.split_once('/') else {
        return Ok(response(StatusCode::BAD_REQUEST, None));
    };
    let Ok(index) = index_text.parse::<usize>() else {
        return Ok(response(StatusCode::BAD_REQUEST, None));
    };
    let Some(endpoint) = BoardEndpoint::from_index(index) else {
        return Ok(response(StatusCode::BAD_REQUEST, None));
    };

    match operation {
        "post" => {
            let body = match Limited::new(request.into_body(), MAX_PACKET_BYTES)
                .collect()
                .await
            {
                Ok(body) => body.to_bytes(),
                Err(_) => return Ok(response(StatusCode::PAYLOAD_TOO_LARGE, None)),
            };
            let status = match state
                .lock()
                .await
                .post(endpoint, BoardPacket::new(body.to_vec()))
            {
                Ok(_) => StatusCode::NO_CONTENT,
                Err(BoardError::PacketTooLarge { .. }) => StatusCode::PAYLOAD_TOO_LARGE,
                Err(_) => StatusCode::INTERNAL_SERVER_ERROR,
            };
            Ok(response(status, None))
        }
        "read" => {
            let snapshot = state.lock().await.read(endpoint);
            Ok(response(
                if snapshot.is_empty() {
                    StatusCode::NO_CONTENT
                } else {
                    StatusCode::OK
                },
                (!snapshot.is_empty()).then(|| encode_snapshot(&snapshot)),
            ))
        }
        _ => Ok(response(StatusCode::METHOD_NOT_ALLOWED, None)),
    }
}

fn encode_snapshot(snapshot: &BoardEndpointSnapshot) -> Vec<u8> {
    let mut encoded = Vec::new();
    encoded.push(snapshot.slots().len() as u8);
    for slot in snapshot.slots() {
        encoded.push(slot.slot() as u8);
        encoded.extend_from_slice(&slot.revision().to_le_bytes());
        let packet = slot.packet().as_bytes();
        encoded.extend_from_slice(&(packet.len() as u32).to_le_bytes());
        encoded.extend_from_slice(packet);
    }
    encoded
}

fn response(status: StatusCode, body: Option<Vec<u8>>) -> Response<Full<Bytes>> {
    let mut response = Response::new(Full::new(Bytes::from(body.clone().unwrap_or_default())));
    *response.status_mut() = status;
    if body.is_some() {
        response
            .headers_mut()
            .insert(CONTENT_TYPE, "application/octet-stream".parse().unwrap());
    }
    response
}

#[cfg(test)]
mod tests {
    use super::*;
    use http_body_util::BodyExt;
    use portal::InMemoryBoard;
    use tokio::net::TcpStream;

    #[tokio::test]
    async fn plain_http_round_trips_opaque_packet_bytes() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(serve(listener, InMemoryBoard::new()));

        let stream = TcpStream::connect(address).await.unwrap();
        let (mut sender, connection) = hyper::client::conn::http1::handshake(TokioIo::new(stream))
            .await
            .unwrap();
        let driver = tokio::spawn(connection);
        let packet = Bytes::from_static(&[0x00, 0xff, 0x10, 0x80]);
        let post = Request::builder()
            .method(Method::POST)
            .uri(format!("http://{address}/board/v1/endpoint/03/post"))
            .body(Full::new(packet.clone()))
            .unwrap();
        let response = sender.send_request(post).await.unwrap();
        assert_eq!(response.status(), StatusCode::NO_CONTENT);
        response.into_body().collect().await.unwrap();

        let read = Request::builder()
            .method(Method::POST)
            .uri(format!("http://{address}/board/v1/endpoint/03/read"))
            .body(Full::new(Bytes::new()))
            .unwrap();
        let response = sender.send_request(read).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let snapshot = response.into_body().collect().await.unwrap().to_bytes();
        assert!(snapshot
            .windows(packet.len())
            .any(|window| window == packet));

        driver.abort();
        server.abort();
    }
}
