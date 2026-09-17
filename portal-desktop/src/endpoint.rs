use super::*;

pub async fn run_rescue_endpoint(
    listen: SocketAddr,
    cert_path: &Path,
    board_certificate: Option<&Path>,
    composition_path: &Path,
) -> Result<(), Box<dyn Error + Send + Sync>> {
    run_rescue_endpoint_with_address(
        listen,
        listen,
        cert_path,
        board_certificate,
        composition_path,
    )
    .await
}

pub async fn run_rescue_endpoint_with_address(
    listen: SocketAddr,
    rendezvous_address: SocketAddr,
    cert_path: &Path,
    board_certificate: Option<&Path>,
    composition_path: &Path,
) -> Result<(), Box<dyn Error + Send + Sync>> {
    run_rescue_endpoint_with_address_and_completion_marker(
        listen,
        rendezvous_address,
        cert_path,
        board_certificate,
        composition_path,
        None,
    )
    .await
}

pub async fn run_rescue_endpoint_with_address_and_completion_marker(
    listen: SocketAddr,
    rendezvous_address: SocketAddr,
    cert_path: &Path,
    board_certificate: Option<&Path>,
    composition_path: &Path,
    completion_marker: Option<&Path>,
) -> Result<(), Box<dyn Error + Send + Sync>> {
    run(
        listen,
        rendezvous_address,
        cert_path,
        board_certificate,
        composition_path,
        completion_marker,
    )
    .await
}

pub(super) async fn run(
    listen: SocketAddr,
    rendezvous_address: SocketAddr,
    cert_path: &Path,
    board_certificate: Option<&Path>,
    composition_path: &Path,
    completion_marker: Option<&Path>,
) -> Result<(), Box<dyn Error + Send + Sync>> {
    let composition = verify_composition(composition_path)?;
    let channel = composition.channel.channel(
        &composition.portal_entropy_hex,
        composition.policy.confirmations,
    )?;
    let board = BoardConfig::from_manifest(&composition.board, board_certificate)?;
    let portal = Portal::new();
    let (server_config, certificate) = server_config()?;
    write_certificate(cert_path, &certificate)?;
    let rendezvous = RendezvousContext::new(
        rendezvous_address.to_string(),
        "localhost",
        certificate.as_ref().to_vec(),
    )?;
    let session_nonce = rendezvous.session_nonce().to_vec();
    let endpoint = quinn::Endpoint::server(server_config, listen)?;
    let mut provider = BoardRendezvousProvider::from_config(&board, channel.clone())?;
    let announcement = rendezvous.clone();
    let mut publish_handle = Some(tokio::spawn(async move {
        provider.publish_forever(&announcement).await
    }));
    let session = BoardMovement::new()
        .negotiate(rendezvous)
        .begin_tunnel()
        .bind(AdminProfile::new()?);
    println!("portal endpoint phase: {:?}", portal.phase());
    println!("PORTAL_BOARD_POLICY_SOURCE=verified-manifest");
    println!(
        "PORTAL_BOARD_REPLICATION=full-packet-replication-v1 quorum={}",
        composition.policy.redundancy.quorum
    );
    println!("endpoint protocol: {}", session.hint().identifier());
    println!("endpoint rendezvous: {}", session.rendezvous().address());
    println!("endpoint listening on {listen}");
    println!("PORTAL_ENDPOINT_READY=1");
    println!("endpoint certificate: {}", cert_path.display());
    std::io::stdout().flush()?;

    let session_result = loop {
        let Some(incoming) = endpoint.accept().await else {
            break Err("endpoint closed".into());
        };
        let connection = match incoming.await {
            Ok(connection) => connection,
            Err(error) => {
                eprintln!("endpoint handshake failed: {error}");
                println!("PORTAL_ENDPOINT_RETRY=1");
                continue;
            }
        };
        println!("endpoint accepted {}", connection.remote_address());
        println!("PORTAL_ENDPOINT_ACCEPTED=1");
        std::io::stdout().flush()?;
        match handle_endpoint_connection(connection, &channel, &session_nonce, completion_marker)
            .await
        {
            Ok(()) => break Ok(()),
            Err(error) => {
                eprintln!("endpoint connection failed: {error}");
                println!("PORTAL_ENDPOINT_RETRY=1");
            }
        }
    };
    if let Some(handle) = publish_handle.take() {
        handle.abort();
        println!("PORTAL_BOARD_PUBLISH=stopped after tunnel establishment");
    }
    endpoint.wait_idle().await;
    session_result
}

async fn handle_endpoint_connection(
    connection: quinn::Connection,
    channel: &PortalChannel,
    session_nonce: &[u8],
    completion_marker: Option<&Path>,
) -> Result<(), Box<dyn Error + Send + Sync>> {
    let mut h3_connection =
        h3::server::Connection::new(h3_quinn::Connection::new(connection)).await?;
    let Some(time_resolver) = h3_connection.accept().await? else {
        return Err("HTTP/3 connection closed before the request".into());
    };
    let (endpoint_received, endpoint_sent) =
        handle_time_request(time_resolver, channel, session_nonce).await?;
    let Some(time_confirmation_resolver) = h3_connection.accept().await? else {
        return Err("HTTP/3 connection closed before time confirmation".into());
    };
    let agreement = handle_time_confirmation(
        time_confirmation_resolver,
        channel,
        session_nonce,
        endpoint_received,
        endpoint_sent,
    )
    .await?;
    println!("PORTAL_TIME_AGREEMENT=established");
    let mut prepared_boot_image = None;
    let mut reboot_requested = false;
    let mut completion_requested = false;
    loop {
        let action_resolver = match h3_connection.accept().await {
            Ok(Some(resolver)) => resolver,
            Ok(None) => return Ok(()),
            Err(error) if error.is_h3_no_error() => return Ok(()),
            Err(error) => return Err(error.into()),
        };
        handle_request(
            action_resolver,
            channel,
            &agreement,
            &mut prepared_boot_image,
            &mut reboot_requested,
            &mut completion_requested,
            completion_marker,
        )
        .await?;
        println!("PORTAL_RESPONSE_FLUSH=begin");
        println!("PORTAL_RESPONSE_FLUSH=complete");
        if reboot_requested {
            return Ok(());
        }
        if completion_requested {
            return Ok(());
        }
    }
}

async fn handle_request<C>(
    resolver: h3::server::RequestResolver<C, Bytes>,
    channel: &PortalChannel,
    agreement: &WakeTimeAgreement,
    prepared_boot_image: &mut Option<BootImageInstruction>,
    reboot_requested: &mut bool,
    completion_requested: &mut bool,
    completion_marker: Option<&Path>,
) -> Result<(), Box<dyn Error + Send + Sync>>
where
    C: h3::quic::Connection<Bytes>,
    C::BidiStream: h3::quic::BidiStream<Bytes>,
{
    let (request, mut stream) = resolver.resolve_request().await?;
    let provided_proof = request
        .headers()
        .get(SESSION_PROOF_HEADER)
        .ok_or("missing operator session proof")?
        .to_str()?;
    let expected_proof = channel.session_proof_hex(agreement.session_nonce(), "operator");
    if provided_proof != expected_proof {
        return Err("operator session proof was invalid".into());
    }
    let action = ActionValidity::new(
        header_text(request.headers(), ACTION_ID_HEADER)?,
        header_u64(request.headers(), ACTION_SEQUENCE_HEADER)?,
        agreement.session_nonce(),
        header_i64(request.headers(), ACTION_NOT_BEFORE_HEADER)?,
        header_i64(request.headers(), ACTION_EXPIRES_HEADER)?,
    )?;
    let endpoint_now = unix_millis()?;
    if let Err(error) = agreement.accepts_action(&action, ClockRole::Endpoint, endpoint_now) {
        let shared_window = agreement.shared_window(ClockRole::Endpoint, endpoint_now)?;
        eprintln!(
            "PORTAL_ACTION_REJECT reason={error} now={endpoint_now} shared={}..{} action={}..{} offset={} uncertainty={} valid_until={}",
            shared_window.earliest_millis(),
            shared_window.latest_millis(),
            action.not_before_millis(),
            action.expires_at_millis(),
            agreement.endpoint_offset_millis(),
            agreement.uncertainty_millis(),
            agreement.valid_until_shared_millis()
        );
        return Err(error.into());
    }
    match request.uri().path() {
        INVENTORY_PATH => {
            if action.action_id() != INVENTORY_ACTION_ID {
                return Err("target inventory request used the wrong action id".into());
            }
            let request_body = collect_server_body(&mut stream).await?;
            if !request_body.is_empty() {
                return Err("target inventory request must not contain a body".into());
            }
            let inventory = admin::collect_target_inventory();
            let response = Response::builder()
                .status(StatusCode::OK)
                .header(CONTENT_TYPE, "application/grpc")
                .header(
                    SESSION_PROOF_HEADER,
                    channel.session_proof_hex(agreement.session_nonce(), "endpoint"),
                )
                .body(())?;
            stream.send_response(response).await?;
            stream
                .send_data(Bytes::from(inventory.encode_grpc_frame()))
                .await?;
            let mut trailers = HeaderMap::new();
            trailers.insert("grpc-status", HeaderValue::from_static("0"));
            stream.send_trailers(trailers).await?;
            finish_server_stream(&mut stream).await?;
            println!(
                "endpoint inventory devices={} complete={}",
                inventory.devices().len(),
                inventory.complete()
            );
        }
        PREPARE_BOOT_IMAGE_PATH => {
            if action.action_id() != PREPARE_BOOT_IMAGE_ACTION_ID {
                return Err("boot-image prepare request used the wrong action id".into());
            }
            let instruction = admin::boot_image_instruction(request.headers())?;
            let identity = admin::target_identity(request.headers())?;
            admin::validate_boot_target(&instruction)?;
            admin::validate_target_identity(instruction.target(), &identity)?;
            let plan = BootImagePlanResponse::new(
                "prepared",
                instruction.target(),
                instruction.image_bytes(),
                instruction.image_sha256(),
            );
            *prepared_boot_image = Some(instruction.clone());
            let request_body = collect_server_body(&mut stream).await?;
            if !request_body.is_empty() {
                return Err("boot-image prepare request must not contain a body".into());
            }
            let response = Response::builder()
                .status(StatusCode::OK)
                .header(CONTENT_TYPE, "application/grpc")
                .header(
                    SESSION_PROOF_HEADER,
                    channel.session_proof_hex(agreement.session_nonce(), "endpoint"),
                )
                .body(())?;
            stream.send_response(response).await?;
            stream
                .send_data(Bytes::from(plan.encode_grpc_frame()))
                .await?;
            let mut trailers = HeaderMap::new();
            trailers.insert("grpc-status", HeaderValue::from_static("0"));
            stream.send_trailers(trailers).await?;
            finish_server_stream(&mut stream).await?;
            println!(
                "PORTAL_BOOT_IMAGE=prepared target={} bytes={} sha256={}",
                instruction.target(),
                instruction.image_bytes(),
                instruction.image_sha256()
            );
        }
        PARTITION_TARGET_PATH => {
            if action.action_id() != PARTITION_TARGET_ACTION_ID {
                return Err("target partition request used the wrong action id".into());
            }
            let target_path = header_text(request.headers(), TARGET_PATH_HEADER)?;
            let identity = admin::target_identity(request.headers())?;
            let request_body = collect_server_body(&mut stream).await?;
            if !request_body.is_empty() {
                return Err("target partition request must not contain a body".into());
            }
            admin::partition_target(&target_path, &identity).await?;
            let response = Response::builder()
                .status(StatusCode::OK)
                .header(CONTENT_TYPE, "application/grpc")
                .header(
                    SESSION_PROOF_HEADER,
                    channel.session_proof_hex(agreement.session_nonce(), "endpoint"),
                )
                .body(())?;
            stream.send_response(response).await?;
            stream
                .send_data(Bytes::from(
                    TargetPartitionResponse::partitioned().encode_grpc_frame(),
                ))
                .await?;
            let mut trailers = HeaderMap::new();
            trailers.insert("grpc-status", HeaderValue::from_static("0"));
            stream.send_trailers(trailers).await?;
            finish_server_stream(&mut stream).await?;
            println!("PORTAL_TARGET_PARTITIONED target={target_path}");
        }
        INSTALL_PARTITION_PATH => {
            if action.action_id() != INSTALL_PARTITION_ACTION_ID {
                return Err("partition install request used the wrong action id".into());
            }
            let instruction = admin::partition_image_instruction(request.headers())?;
            let identity = admin::target_identity(request.headers())?;
            admin::write_partition_image(&mut stream, &instruction, &identity).await?;
            let response = Response::builder()
                .status(StatusCode::OK)
                .header(CONTENT_TYPE, "application/grpc")
                .header(
                    SESSION_PROOF_HEADER,
                    channel.session_proof_hex(agreement.session_nonce(), "endpoint"),
                )
                .body(())?;
            stream.send_response(response).await?;
            stream
                .send_data(Bytes::from(
                    TargetPartitionResponse::partitioned().encode_grpc_frame(),
                ))
                .await?;
            let mut trailers = HeaderMap::new();
            trailers.insert("grpc-status", HeaderValue::from_static("0"));
            stream.send_trailers(trailers).await?;
            finish_server_stream(&mut stream).await?;
            println!(
                "PORTAL_PARTITION_WRITTEN partition={} bytes={} sha256={}",
                instruction.partition(),
                instruction.image_bytes(),
                instruction.image_sha256()
            );
        }
        SERVICE_PATH_ONLY => {
            if action.action_id() != "portal.ping" {
                return Err("Ping request used the wrong action id".into());
            }
            let request_body = collect_server_body(&mut stream).await?;
            let request_message = PingRequest::decode_grpc_frame(&request_body)
                .map_err(|error| format!("invalid Ping request: {error:?}"))?;
            let response_message =
                PingResponse::new(format!("endpoint received: {}", request_message.message()));

            let response = Response::builder()
                .status(StatusCode::OK)
                .header(CONTENT_TYPE, "application/grpc")
                .header(
                    "portal-session-proof",
                    channel.session_proof_hex(agreement.session_nonce(), "endpoint"),
                )
                .body(())?;
            stream.send_response(response).await?;
            stream
                .send_data(Bytes::from(response_message.encode_grpc_frame()))
                .await?;

            let mut trailers = HeaderMap::new();
            trailers.insert("grpc-status", HeaderValue::from_static("0"));
            stream.send_trailers(trailers).await?;
            finish_server_stream(&mut stream).await?;
            println!(
                "endpoint served {} {}",
                request.method(),
                request.uri().path()
            );
        }
        BOOT_IMAGE_PATH => {
            if action.action_id() != BOOT_IMAGE_ACTION_ID {
                return Err("boot-image request used the wrong action id".into());
            }
            let instruction = admin::boot_image_instruction(request.headers())?;
            let identity = admin::target_identity(request.headers())?;
            admin::validate_boot_target(&instruction)?;
            admin::validate_target_identity(instruction.target(), &identity)?;
            if header_text(request.headers(), BOOT_IMAGE_PLAN_HEADER)? != "prepared" {
                return Err("boot-image write did not present the current prepare plan".into());
            }
            let Some(prepared) = prepared_boot_image.as_ref() else {
                return Err("boot-image write requires a prepare action first".into());
            };
            if !admin::prepared_instruction_matches(Some(prepared), &instruction) {
                return Err("boot-image write does not match the prepared plan".into());
            }
            admin::write_boot_image(&mut stream, &instruction).await?;
            *prepared_boot_image = None;

            let response = Response::builder()
                .status(StatusCode::OK)
                .header(CONTENT_TYPE, "application/octet-stream")
                .header(
                    SESSION_PROOF_HEADER,
                    channel.session_proof_hex(agreement.session_nonce(), "endpoint"),
                )
                .header(BOOT_IMAGE_RESULT_HEADER, "written")
                .header(BOOT_IMAGE_TARGET_HEADER, instruction.target())
                .header(
                    BOOT_IMAGE_BYTES_HEADER,
                    instruction.image_bytes().to_string(),
                )
                .header(BOOT_IMAGE_SHA256_HEADER, instruction.image_sha256())
                .body(())?;
            stream.send_response(response).await?;
            finish_server_stream(&mut stream).await?;
            println!(
                "endpoint wrote boot image target={} bytes={} sha256={}",
                instruction.target(),
                instruction.image_bytes(),
                instruction.image_sha256()
            );
        }
        REBOOT_PATH => {
            if action.action_id() != REBOOT_ACTION_ID {
                return Err("reboot request used the wrong action id".into());
            }
            let request_body = collect_server_body(&mut stream).await?;
            if !request_body.is_empty() {
                return Err("reboot request must not contain a body".into());
            }
            let response = Response::builder()
                .status(StatusCode::OK)
                .header(CONTENT_TYPE, "application/grpc")
                .header(
                    SESSION_PROOF_HEADER,
                    channel.session_proof_hex(agreement.session_nonce(), "endpoint"),
                )
                .body(())?;
            stream.send_response(response).await?;
            stream
                .send_data(Bytes::from(RebootResponse::scheduled().encode_grpc_frame()))
                .await?;
            let mut trailers = HeaderMap::new();
            trailers.insert("grpc-status", HeaderValue::from_static("0"));
            stream.send_trailers(trailers).await?;
            finish_server_stream(&mut stream).await?;
            admin::schedule_reboot();
            println!("PORTAL_REBOOT=scheduled");
            *reboot_requested = true;
        }
        COMPLETE_PATH => {
            if action.action_id() != COMPLETE_ACTION_ID {
                return Err("Void first-boot completion used the wrong action id".into());
            }
            let completion_marker = completion_marker
                .ok_or("Void first-boot completion is not enabled for this endpoint")?;
            let request_body = collect_server_body(&mut stream).await?;
            if !request_body.is_empty() {
                return Err("Void first-boot completion request must not contain a body".into());
            }
            let response = Response::builder()
                .status(StatusCode::OK)
                .header(CONTENT_TYPE, "application/grpc")
                .header(
                    SESSION_PROOF_HEADER,
                    channel.session_proof_hex(agreement.session_nonce(), "endpoint"),
                )
                .body(())?;
            stream.send_response(response).await?;
            stream
                .send_data(Bytes::from(
                    CompletionResponse::completed().encode_grpc_frame(),
                ))
                .await?;
            let mut trailers = HeaderMap::new();
            trailers.insert("grpc-status", HeaderValue::from_static("0"));
            stream.send_trailers(trailers).await?;
            finish_server_stream(&mut stream).await?;
            fs::write(completion_marker, b"complete\n")?;
            *completion_requested = true;
            println!("PORTAL_VOID_FIRST_BOOT=completion-accepted");
        }
        EVIDENCE_PATH => {
            if action.action_id() != EVIDENCE_ACTION_ID {
                return Err("evidence request used the wrong action id".into());
            }
            let request_body = collect_server_body(&mut stream).await?;
            if !request_body.is_empty() {
                return Err("evidence request must not contain a body".into());
            }
            let evidence = evidence::collect_evidence();
            let response = Response::builder()
                .status(StatusCode::OK)
                .header(CONTENT_TYPE, "application/grpc")
                .header(
                    SESSION_PROOF_HEADER,
                    channel.session_proof_hex(agreement.session_nonce(), "endpoint"),
                )
                .body(())?;
            stream.send_response(response).await?;
            stream
                .send_data(Bytes::from(evidence.encode_grpc_frame()))
                .await?;
            let mut trailers = HeaderMap::new();
            trailers.insert("grpc-status", HeaderValue::from_static("0"));
            stream.send_trailers(trailers).await?;
            finish_server_stream(&mut stream).await?;
            println!(
                "endpoint collected evidence platform={} entries={}",
                evidence.platform(),
                evidence.entries().len()
            );
        }
        FRAME_PATH => {
            if action.action_id() != FRAME_ACTION_ID {
                return Err("frame request used the wrong action id".into());
            }
            let request_body = collect_server_body(&mut stream).await?;
            if !request_body.is_empty() {
                return Err("frame request must not contain a body".into());
            }
            let frame = evidence::capture_frame().await;
            let response = Response::builder()
                .status(StatusCode::OK)
                .header(CONTENT_TYPE, "application/grpc")
                .header(
                    SESSION_PROOF_HEADER,
                    channel.session_proof_hex(agreement.session_nonce(), "endpoint"),
                )
                .body(())?;
            stream.send_response(response).await?;
            stream
                .send_data(Bytes::from(frame.encode_grpc_frame()))
                .await?;
            let mut trailers = HeaderMap::new();
            trailers.insert("grpc-status", HeaderValue::from_static("0"));
            stream.send_trailers(trailers).await?;
            finish_server_stream(&mut stream).await?;
            println!(
                "endpoint captured frame status={} width={} height={}",
                frame.status(),
                frame.width(),
                frame.height()
            );
        }
        path => return Err(format!("unsupported Portal request path: {path}").into()),
    }
    Ok(())
}

async fn handle_time_request<C>(
    resolver: h3::server::RequestResolver<C, Bytes>,
    channel: &PortalChannel,
    session_nonce: &[u8],
) -> Result<(i64, i64), Box<dyn Error + Send + Sync>>
where
    C: h3::quic::Connection<Bytes>,
    C::BidiStream: h3::quic::BidiStream<Bytes>,
{
    let (request, mut stream) = resolver.resolve_request().await?;
    if request.uri().path() != "/portal.v1.Portal/Time" {
        return Err("first tunnel request must negotiate time".into());
    }
    let provided_proof = request
        .headers()
        .get(SESSION_PROOF_HEADER)
        .ok_or("missing operator session proof")?
        .to_str()?;
    if provided_proof != channel.session_proof_hex(session_nonce, "operator") {
        return Err("operator time proof was invalid".into());
    }
    let endpoint_received = unix_millis()?;
    let endpoint_sent = unix_millis()?;
    let response = Response::builder()
        .status(StatusCode::OK)
        .header(TIME_ENDPOINT_RECEIVED_HEADER, endpoint_received.to_string())
        .header(TIME_ENDPOINT_SENT_HEADER, endpoint_sent.to_string())
        .header(
            SESSION_PROOF_HEADER,
            channel.session_proof_hex(session_nonce, "endpoint"),
        )
        .body(())?;
    stream.send_response(response).await?;
    finish_server_stream(&mut stream).await?;
    Ok((endpoint_received, endpoint_sent))
}

async fn handle_time_confirmation<C>(
    resolver: h3::server::RequestResolver<C, Bytes>,
    channel: &PortalChannel,
    session_nonce: &[u8],
    endpoint_received: i64,
    endpoint_sent: i64,
) -> Result<WakeTimeAgreement, Box<dyn Error + Send + Sync>>
where
    C: h3::quic::Connection<Bytes>,
    C::BidiStream: h3::quic::BidiStream<Bytes>,
{
    let (request, mut stream) = resolver.resolve_request().await?;
    if request.uri().path() != TIME_CONFIRM_PATH {
        return Err("second tunnel request must confirm time".into());
    }
    let provided_proof = request
        .headers()
        .get(SESSION_PROOF_HEADER)
        .ok_or("missing operator time confirmation proof")?
        .to_str()?;
    if provided_proof != channel.session_proof_hex(session_nonce, "operator") {
        return Err("operator time confirmation proof was invalid".into());
    }
    let operator_sent = header_i64(request.headers(), TIME_OPERATOR_SENT_HEADER)?;
    let provided_endpoint_received = header_i64(request.headers(), TIME_ENDPOINT_RECEIVED_HEADER)?;
    let provided_endpoint_sent = header_i64(request.headers(), TIME_ENDPOINT_SENT_HEADER)?;
    let operator_received = header_i64(request.headers(), TIME_OPERATOR_RECEIVED_HEADER)?;
    if provided_endpoint_received != endpoint_received || provided_endpoint_sent != endpoint_sent {
        return Err("operator time confirmation did not match the time response".into());
    }
    let agreement = WakeTimeAgreement::negotiate(
        session_nonce,
        operator_sent,
        endpoint_received,
        endpoint_sent,
        operator_received,
        TIME_CLOCK_UNCERTAINTY_MILLIS,
        TIME_AGREEMENT_LIFETIME_MILLIS,
    )?;
    let response = Response::builder().status(StatusCode::OK).body(())?;
    stream.send_response(response).await?;
    finish_server_stream(&mut stream).await?;
    Ok(agreement)
}

async fn finish_server_stream<S>(
    stream: &mut h3::server::RequestStream<S, Bytes>,
) -> Result<(), StreamError>
where
    S: h3::quic::BidiStream<Bytes>,
{
    match stream.finish().await {
        Ok(()) => Ok(()),
        Err(StreamError::RemoteTerminate { code, .. })
            if code == h3::error::Code::H3_NO_ERROR || code.value() == 0 =>
        {
            Ok(())
        }
        Err(error) => Err(error),
    }
}
