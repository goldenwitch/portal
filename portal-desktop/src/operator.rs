use super::*;

pub(super) struct OperatorOptions<'a> {
    pub(super) board_certificate: Option<&'a Path>,
    pub(super) composition_path: &'a Path,
    pub(super) boot_image: Option<&'a Path>,
    pub(super) target_device: Option<&'a str>,
    pub(super) inventory_output: Option<&'a Path>,
    pub(super) partition_target: Option<&'a str>,
    pub(super) partition_image: Option<&'a Path>,
    pub(super) partition_device: Option<&'a str>,
    pub(super) partition_parent: Option<&'a str>,
    pub(super) complete: bool,
    pub(super) reboot: bool,
    pub(super) evidence_output: Option<&'a Path>,
    pub(super) screenshot_output: Option<&'a Path>,
}

pub(super) async fn run(options: OperatorOptions<'_>) -> Result<(), Box<dyn Error + Send + Sync>> {
    let OperatorOptions {
        board_certificate,
        composition_path,
        boot_image,
        target_device,
        inventory_output,
        partition_target,
        partition_image,
        partition_device,
        partition_parent,
        complete,
        reboot,
        evidence_output,
        screenshot_output,
    } = options;
    let composition = verify_composition(composition_path)?;
    let channel = composition.channel.channel(
        &composition.portal_entropy_hex,
        composition.policy.confirmations,
    )?;
    let prepared_boot_image = match boot_image {
        Some(path) => Some(prepare_boot_image(path).await?),
        None => None,
    };
    let prepared_partition_image = match partition_image {
        Some(path) => Some(prepare_boot_image(path).await?),
        None => None,
    };
    let board = BoardConfig::from_manifest(&composition.board, board_certificate)?;
    let portal = Portal::new();
    let mut provider = BoardRendezvousProvider::from_config(&board, channel.clone())?;
    println!("operator waiting for board rendezvous; press Ctrl-C to cancel");
    let rendezvous = tokio::select! {
        rendezvous = provider.resolve() => rendezvous?,
        signal = tokio::signal::ctrl_c() => {
            signal?;
            return Err("operator cancelled while waiting for board rendezvous".into());
        }
    };
    println!("PORTAL_BOARD_POLICY_SOURCE=verified-manifest");
    println!(
        "PORTAL_BOARD_REPLICATION=full-packet-replication-v1 quorum={}",
        composition.policy.redundancy.quorum
    );
    let connect: SocketAddr = rendezvous.address().parse()?;
    println!(
        "operator rendezvous candidate: {} server_name={} connect={}",
        rendezvous.address(),
        rendezvous.server_name(),
        connect
    );
    let session = BoardMovement::new()
        .negotiate(rendezvous.clone())
        .begin_tunnel()
        .bind(AdminProfile::new()?);
    let client_config = client_config(&rendezvous)?;
    let local_bind = if connect.is_ipv4() {
        SocketAddr::from(([0, 0, 0, 0], 0))
    } else {
        SocketAddr::from(([0; 8], 0))
    };
    println!("operator local bind: {local_bind}");
    let mut endpoint = quinn::Endpoint::client(local_bind)?;
    endpoint.set_default_client_config(client_config);

    let connecting = endpoint.connect(connect, rendezvous.server_name())?;
    let connection = connecting.await.map_err(|error| {
        format!(
            "operator direct tunnel connect to {} (server_name={}) failed: {error:?}",
            connect,
            rendezvous.server_name()
        )
    })?;
    println!("portal operator phase: {:?}", portal.phase());
    println!("operator protocol: {}", session.hint().identifier());
    println!("operator rendezvous: {}", session.rendezvous().address());
    println!("operator connected to {}", connection.remote_address());
    let h3_connection = h3_quinn::Connection::new(connection);
    let (mut driver, mut send_request) = h3::client::new(h3_connection).await?;

    let drive = async move {
        Err::<(), ConnectionError>(std::future::poll_fn(|context| driver.poll_close(context)).await)
    };
    let request = async move {
        let operator_sent = unix_millis()?;
        let time_request = Request::builder()
            .method("POST")
            .uri(TIME_PATH)
            .header(
                SESSION_PROOF_HEADER,
                channel.session_proof_hex(rendezvous.session_nonce(), "operator"),
            )
            .header(TIME_OPERATOR_SENT_HEADER, operator_sent.to_string())
            .body(())?;
        let mut time_stream = send_request.send_request(time_request).await?;
        time_stream.finish().await?;
        let time_response = time_stream.recv_response().await?;
        if time_response.status() != StatusCode::OK {
            return Err(format!(
                "unexpected time response status: {}",
                time_response.status()
            )
            .into());
        }
        let endpoint_received = header_i64(time_response.headers(), TIME_ENDPOINT_RECEIVED_HEADER)?;
        let endpoint_sent = header_i64(time_response.headers(), TIME_ENDPOINT_SENT_HEADER)?;
        let endpoint_proof = header_text(time_response.headers(), SESSION_PROOF_HEADER)?;
        if endpoint_proof != channel.session_proof_hex(rendezvous.session_nonce(), "endpoint") {
            return Err("endpoint time proof was invalid".into());
        }
        let operator_received = unix_millis()?;
        let agreement = WakeTimeAgreement::negotiate(
            rendezvous.session_nonce(),
            operator_sent,
            endpoint_received,
            endpoint_sent,
            operator_received,
            TIME_CLOCK_UNCERTAINTY_MILLIS,
            TIME_AGREEMENT_LIFETIME_MILLIS,
        )?;
        let confirmation_request = Request::builder()
            .method("POST")
            .uri(TIME_CONFIRM_URI)
            .header(
                SESSION_PROOF_HEADER,
                channel.session_proof_hex(rendezvous.session_nonce(), "operator"),
            )
            .header(TIME_OPERATOR_SENT_HEADER, operator_sent.to_string())
            .header(TIME_ENDPOINT_RECEIVED_HEADER, endpoint_received.to_string())
            .header(TIME_ENDPOINT_SENT_HEADER, endpoint_sent.to_string())
            .header(TIME_OPERATOR_RECEIVED_HEADER, operator_received.to_string())
            .body(())?;
        let mut confirmation_stream = send_request.send_request(confirmation_request).await?;
        confirmation_stream.finish().await?;
        let confirmation_response = confirmation_stream.recv_response().await?;
        if confirmation_response.status() != StatusCode::OK {
            return Err(format!(
                "unexpected time confirmation status: {}",
                confirmation_response.status()
            )
            .into());
        }
        println!("PORTAL_TIME_AGREEMENT=established");
        let action_window = agreement.action_window()?;
        let action_id = if inventory_output.is_some()
            || partition_target.is_some()
            || prepared_partition_image.is_some()
        {
            INVENTORY_ACTION_ID
        } else if prepared_boot_image.is_some() {
            BOOT_IMAGE_ACTION_ID
        } else if evidence_output.is_some() {
            EVIDENCE_ACTION_ID
        } else if screenshot_output.is_some() {
            FRAME_ACTION_ID
        } else if complete {
            COMPLETE_ACTION_ID
        } else {
            "portal.ping"
        };
        let action = ActionValidity::new(
            action_id,
            1,
            rendezvous.session_nonce(),
            action_window.earliest_millis(),
            agreement.valid_until_shared_millis(),
        )?;
        agreement.accepts_action(&action, ClockRole::Operator, unix_millis()?)?;

        if complete {
            let request = Request::builder()
                .method("POST")
                .uri(COMPLETE_URI)
                .header(CONTENT_TYPE, "application/grpc")
                .header(
                    SESSION_PROOF_HEADER,
                    channel.session_proof_hex(rendezvous.session_nonce(), "operator"),
                )
                .header(ACTION_ID_HEADER, action.action_id())
                .header(ACTION_SEQUENCE_HEADER, action.sequence().to_string())
                .header(
                    ACTION_NOT_BEFORE_HEADER,
                    action.not_before_millis().to_string(),
                )
                .header(
                    ACTION_EXPIRES_HEADER,
                    action.expires_at_millis().to_string(),
                )
                .body(())?;
            let mut stream = send_request.send_request(request).await?;
            stream.finish().await?;
            let response = stream.recv_response().await?;
            if response.status() != StatusCode::OK {
                return Err(format!(
                    "unexpected Void first-boot completion status: {}",
                    response.status()
                )
                .into());
            }
            let endpoint_proof = header_text(response.headers(), SESSION_PROOF_HEADER)?;
            if endpoint_proof != channel.session_proof_hex(rendezvous.session_nonce(), "endpoint") {
                return Err("endpoint completion proof was invalid".into());
            }
            let response_body = collect_client_body(&mut stream).await?;
            let completion = CompletionResponse::decode_grpc_frame(&response_body)
                .map_err(|error| format!("invalid completion response: {error:?}"))?;
            if completion.status() != "completed" {
                return Err("endpoint did not accept Void first-boot completion".into());
            }
            let trailers = stream
                .recv_trailers()
                .await?
                .ok_or("missing completion gRPC trailers")?;
            if trailers.get("grpc-status") != Some(&HeaderValue::from_static("0")) {
                return Err("completion gRPC status was not successful".into());
            }
            println!("PORTAL_VOID_FIRST_BOOT=complete");
        } else if let Some(output_path) = inventory_output {
            let request = Request::builder()
                .method("POST")
                .uri(INVENTORY_URI)
                .header(CONTENT_TYPE, "application/grpc")
                .header(
                    SESSION_PROOF_HEADER,
                    channel.session_proof_hex(rendezvous.session_nonce(), "operator"),
                )
                .header(ACTION_ID_HEADER, action.action_id())
                .header(ACTION_SEQUENCE_HEADER, action.sequence().to_string())
                .header(
                    ACTION_NOT_BEFORE_HEADER,
                    action.not_before_millis().to_string(),
                )
                .header(
                    ACTION_EXPIRES_HEADER,
                    action.expires_at_millis().to_string(),
                )
                .body(())?;
            let mut stream = send_request.send_request(request).await?;
            stream.finish().await?;
            let response = stream.recv_response().await?;
            if response.status() != StatusCode::OK {
                return Err(format!("unexpected inventory status: {}", response.status()).into());
            }
            let endpoint_proof = header_text(response.headers(), SESSION_PROOF_HEADER)?;
            if endpoint_proof != channel.session_proof_hex(rendezvous.session_nonce(), "endpoint") {
                return Err("endpoint inventory proof was invalid".into());
            }
            let response_body = collect_client_body(&mut stream).await?;
            let inventory = TargetInventoryResponse::decode_grpc_frame(&response_body)
                .map_err(|error| format!("invalid inventory response: {error:?}"))?;
            let trailers = stream
                .recv_trailers()
                .await?
                .ok_or("missing inventory gRPC trailers")?;
            if trailers.get("grpc-status") != Some(&HeaderValue::from_static("0")) {
                return Err("inventory gRPC status was not successful".into());
            }
            write_inventory_report(output_path, &inventory).await?;
            println!(
                "PORTAL_INVENTORY=written path={} devices={} complete={}",
                output_path.display(),
                inventory.devices().len(),
                inventory.complete()
            );
        } else if let Some(target_path) = partition_target {
            let inventory_action = ActionValidity::new(
                INVENTORY_ACTION_ID,
                1,
                rendezvous.session_nonce(),
                action_window.earliest_millis(),
                agreement.valid_until_shared_millis(),
            )?;
            let inventory_request = Request::builder()
                .method("POST")
                .uri(INVENTORY_URI)
                .header(CONTENT_TYPE, "application/grpc")
                .header(
                    SESSION_PROOF_HEADER,
                    channel.session_proof_hex(rendezvous.session_nonce(), "operator"),
                )
                .header(ACTION_ID_HEADER, inventory_action.action_id())
                .header(
                    ACTION_SEQUENCE_HEADER,
                    inventory_action.sequence().to_string(),
                )
                .header(
                    ACTION_NOT_BEFORE_HEADER,
                    inventory_action.not_before_millis().to_string(),
                )
                .header(
                    ACTION_EXPIRES_HEADER,
                    inventory_action.expires_at_millis().to_string(),
                )
                .body(())?;
            let mut inventory_stream = send_request.send_request(inventory_request).await?;
            inventory_stream.finish().await?;
            let inventory_response = inventory_stream.recv_response().await?;
            if inventory_response.status() != StatusCode::OK {
                return Err(format!(
                    "unexpected inventory status: {}",
                    inventory_response.status()
                )
                .into());
            }
            let inventory_body = collect_client_body(&mut inventory_stream).await?;
            let inventory = TargetInventoryResponse::decode_grpc_frame(&inventory_body)
                .map_err(|error| format!("invalid inventory response: {error:?}"))?;
            let target = inventory
                .devices()
                .iter()
                .find(|device| device.path() == target_path)
                .ok_or_else(|| {
                    format!("target device was not present in inventory: {target_path}")
                })?;
            if !target.eligible() {
                return Err(format!(
                    "target device is not eligible: {} reason={}",
                    target.path(),
                    target.reason()
                )
                .into());
            }
            let target_identity =
                TargetIdentity::new(target.model(), target.serial(), target.size_bytes())
                    .map_err(|error| format!("invalid target identity: {error}"))?;
            let partition_action = ActionValidity::new(
                PARTITION_TARGET_ACTION_ID,
                2,
                rendezvous.session_nonce(),
                action_window.earliest_millis(),
                agreement.valid_until_shared_millis(),
            )?;
            let partition_request = Request::builder()
                .method("POST")
                .uri(PARTITION_TARGET_URI)
                .header(CONTENT_TYPE, "application/grpc")
                .header(
                    SESSION_PROOF_HEADER,
                    channel.session_proof_hex(rendezvous.session_nonce(), "operator"),
                )
                .header(ACTION_ID_HEADER, partition_action.action_id())
                .header(
                    ACTION_SEQUENCE_HEADER,
                    partition_action.sequence().to_string(),
                )
                .header(
                    ACTION_NOT_BEFORE_HEADER,
                    partition_action.not_before_millis().to_string(),
                )
                .header(
                    ACTION_EXPIRES_HEADER,
                    partition_action.expires_at_millis().to_string(),
                )
                .header(TARGET_PATH_HEADER, target.path())
                .header(TARGET_MODEL_HEADER, target_identity.model())
                .header(TARGET_SERIAL_HEADER, target_identity.serial())
                .header(TARGET_SIZE_HEADER, target_identity.size_bytes().to_string())
                .body(())?;
            let mut partition_stream = send_request.send_request(partition_request).await?;
            partition_stream.finish().await?;
            let partition_response = partition_stream.recv_response().await?;
            if partition_response.status() != StatusCode::OK {
                return Err(format!(
                    "unexpected target partition status: {}",
                    partition_response.status()
                )
                .into());
            }
            let endpoint_proof = header_text(partition_response.headers(), SESSION_PROOF_HEADER)?;
            if endpoint_proof != channel.session_proof_hex(rendezvous.session_nonce(), "endpoint") {
                return Err("endpoint partition proof was invalid".into());
            }
            let response_body = collect_client_body(&mut partition_stream).await?;
            let partition = TargetPartitionResponse::decode_grpc_frame(&response_body)
                .map_err(|error| format!("invalid target partition response: {error:?}"))?;
            if partition.status() != "partitioned" {
                return Err("endpoint did not report a completed target partition".into());
            }
            println!(
                "PORTAL_TARGET_PARTITIONED path={} model={} serial={} bytes={} layout={}",
                target.path(),
                target.model(),
                target.serial(),
                target.size_bytes(),
                partition.layout()
            );
        } else if let Some(image) = &prepared_partition_image {
            let partition_device = partition_device.ok_or("partition device is required")?;
            let partition_parent = partition_parent.ok_or("partition parent is required")?;
            let inventory_action = ActionValidity::new(
                INVENTORY_ACTION_ID,
                1,
                rendezvous.session_nonce(),
                action_window.earliest_millis(),
                agreement.valid_until_shared_millis(),
            )?;
            let inventory_request = Request::builder()
                .method("POST")
                .uri(INVENTORY_URI)
                .header(CONTENT_TYPE, "application/grpc")
                .header(
                    SESSION_PROOF_HEADER,
                    channel.session_proof_hex(rendezvous.session_nonce(), "operator"),
                )
                .header(ACTION_ID_HEADER, inventory_action.action_id())
                .header(
                    ACTION_SEQUENCE_HEADER,
                    inventory_action.sequence().to_string(),
                )
                .header(
                    ACTION_NOT_BEFORE_HEADER,
                    inventory_action.not_before_millis().to_string(),
                )
                .header(
                    ACTION_EXPIRES_HEADER,
                    inventory_action.expires_at_millis().to_string(),
                )
                .body(())?;
            let mut inventory_stream = send_request.send_request(inventory_request).await?;
            inventory_stream.finish().await?;
            let inventory_response = inventory_stream.recv_response().await?;
            if inventory_response.status() != StatusCode::OK {
                return Err(format!(
                    "unexpected inventory status: {}",
                    inventory_response.status()
                )
                .into());
            }
            let inventory_body = collect_client_body(&mut inventory_stream).await?;
            let inventory = TargetInventoryResponse::decode_grpc_frame(&inventory_body)
                .map_err(|error| format!("invalid inventory response: {error:?}"))?;
            let parent = inventory
                .devices()
                .iter()
                .find(|device| device.path() == partition_parent)
                .ok_or_else(|| {
                    format!("partition parent was not present in inventory: {partition_parent}")
                })?;
            if !parent.eligible() {
                return Err(format!(
                    "partition parent is not eligible: {} reason={}",
                    parent.path(),
                    parent.reason()
                )
                .into());
            }
            let target_identity =
                TargetIdentity::new(parent.model(), parent.serial(), parent.size_bytes())
                    .map_err(|error| format!("invalid target identity: {error}"))?;
            let partition_action = ActionValidity::new(
                INSTALL_PARTITION_ACTION_ID,
                2,
                rendezvous.session_nonce(),
                action_window.earliest_millis(),
                agreement.valid_until_shared_millis(),
            )?;
            let partition_request = Request::builder()
                .method("POST")
                .uri(INSTALL_PARTITION_URI)
                .header(CONTENT_TYPE, "application/octet-stream")
                .header(
                    SESSION_PROOF_HEADER,
                    channel.session_proof_hex(rendezvous.session_nonce(), "operator"),
                )
                .header(ACTION_ID_HEADER, partition_action.action_id())
                .header(
                    ACTION_SEQUENCE_HEADER,
                    partition_action.sequence().to_string(),
                )
                .header(
                    ACTION_NOT_BEFORE_HEADER,
                    partition_action.not_before_millis().to_string(),
                )
                .header(
                    ACTION_EXPIRES_HEADER,
                    partition_action.expires_at_millis().to_string(),
                )
                .header(PARTITION_DEVICE_HEADER, partition_device)
                .header(PARTITION_PARENT_HEADER, partition_parent)
                .header(TARGET_MODEL_HEADER, target_identity.model())
                .header(TARGET_SERIAL_HEADER, target_identity.serial())
                .header(TARGET_SIZE_HEADER, target_identity.size_bytes().to_string())
                .header(BOOT_IMAGE_BYTES_HEADER, image.bytes.to_string())
                .header(BOOT_IMAGE_SHA256_HEADER, image.sha256.as_str())
                .body(())?;
            let mut stream = send_request.send_request(partition_request).await?;
            let mut image_file = tokio_fs::File::open(&image.path).await?;
            let mut buffer = vec![0u8; 1024 * 1024];
            loop {
                let read = image_file.read(&mut buffer).await?;
                if read == 0 {
                    break;
                }
                stream
                    .send_data(Bytes::copy_from_slice(&buffer[..read]))
                    .await?;
            }
            stream.finish().await?;
            let response = stream.recv_response().await?;
            if response.status() != StatusCode::OK {
                return Err(
                    format!("unexpected partition install status: {}", response.status()).into(),
                );
            }
            let endpoint_proof = header_text(response.headers(), SESSION_PROOF_HEADER)?;
            if endpoint_proof != channel.session_proof_hex(rendezvous.session_nonce(), "endpoint") {
                return Err("endpoint partition install proof was invalid".into());
            }
            let response_body = collect_client_body(&mut stream).await?;
            let partition = TargetPartitionResponse::decode_grpc_frame(&response_body)
                .map_err(|error| format!("invalid partition install response: {error:?}"))?;
            if partition.status() != "partitioned" {
                return Err("endpoint did not report a completed partition install".into());
            }
            println!(
                "PORTAL_PARTITION_WRITTEN device={} bytes={} sha256={} layout={}",
                partition_device,
                image.bytes,
                image.sha256,
                partition.layout()
            );
        } else if let Some(image) = &prepared_boot_image {
            let target_device = target_device.ok_or("boot-image target is required")?;
            let instruction =
                BootImageInstruction::new(target_device, image.bytes, image.sha256.clone())
                    .map_err(|error| format!("invalid boot-image instruction: {error:?}"))?;
            let inventory_action = ActionValidity::new(
                INVENTORY_ACTION_ID,
                1,
                rendezvous.session_nonce(),
                action_window.earliest_millis(),
                agreement.valid_until_shared_millis(),
            )?;
            let inventory_request = Request::builder()
                .method("POST")
                .uri(INVENTORY_URI)
                .header(CONTENT_TYPE, "application/grpc")
                .header(
                    SESSION_PROOF_HEADER,
                    channel.session_proof_hex(rendezvous.session_nonce(), "operator"),
                )
                .header(ACTION_ID_HEADER, inventory_action.action_id())
                .header(
                    ACTION_SEQUENCE_HEADER,
                    inventory_action.sequence().to_string(),
                )
                .header(
                    ACTION_NOT_BEFORE_HEADER,
                    inventory_action.not_before_millis().to_string(),
                )
                .header(
                    ACTION_EXPIRES_HEADER,
                    inventory_action.expires_at_millis().to_string(),
                )
                .body(())?;
            let mut inventory_stream = send_request.send_request(inventory_request).await?;
            inventory_stream.finish().await?;
            let inventory_response = inventory_stream.recv_response().await?;
            if inventory_response.status() != StatusCode::OK {
                return Err(format!(
                    "unexpected inventory status: {}",
                    inventory_response.status()
                )
                .into());
            }
            let inventory_body = collect_client_body(&mut inventory_stream).await?;
            let inventory = TargetInventoryResponse::decode_grpc_frame(&inventory_body)
                .map_err(|error| format!("invalid inventory response: {error:?}"))?;
            let target = inventory
                .devices()
                .iter()
                .find(|device| device.path() == instruction.target())
                .ok_or_else(|| {
                    format!(
                        "target device was not present in inventory: {}",
                        instruction.target()
                    )
                })?;
            if !target.eligible() || target.size_bytes() < instruction.image_bytes() {
                return Err(format!(
                    "target device is not eligible: {} reason={} bytes={} image_bytes={}",
                    target.path(),
                    target.reason(),
                    target.size_bytes(),
                    instruction.image_bytes()
                )
                .into());
            }
            println!(
                "PORTAL_TARGET_SELECTED path={} model={} serial={} bytes={} reason={}",
                target.path(),
                target.model(),
                target.serial(),
                target.size_bytes(),
                target.reason()
            );
            let target_identity =
                TargetIdentity::new(target.model(), target.serial(), target.size_bytes())
                    .map_err(|error| format!("invalid target identity: {error}"))?;
            let prepare_action = ActionValidity::new(
                PREPARE_BOOT_IMAGE_ACTION_ID,
                2,
                rendezvous.session_nonce(),
                action_window.earliest_millis(),
                agreement.valid_until_shared_millis(),
            )?;
            let prepare_request = Request::builder()
                .method("POST")
                .uri(PREPARE_BOOT_IMAGE_URI)
                .header(CONTENT_TYPE, "application/octet-stream")
                .header(
                    SESSION_PROOF_HEADER,
                    channel.session_proof_hex(rendezvous.session_nonce(), "operator"),
                )
                .header(ACTION_ID_HEADER, prepare_action.action_id())
                .header(
                    ACTION_SEQUENCE_HEADER,
                    prepare_action.sequence().to_string(),
                )
                .header(
                    ACTION_NOT_BEFORE_HEADER,
                    prepare_action.not_before_millis().to_string(),
                )
                .header(
                    ACTION_EXPIRES_HEADER,
                    prepare_action.expires_at_millis().to_string(),
                )
                .header(BOOT_IMAGE_TARGET_HEADER, instruction.target())
                .header(BOOT_IMAGE_TARGET_MODEL_HEADER, target_identity.model())
                .header(BOOT_IMAGE_TARGET_SERIAL_HEADER, target_identity.serial())
                .header(
                    BOOT_IMAGE_TARGET_SIZE_HEADER,
                    target_identity.size_bytes().to_string(),
                )
                .header(
                    BOOT_IMAGE_BYTES_HEADER,
                    instruction.image_bytes().to_string(),
                )
                .header(BOOT_IMAGE_SHA256_HEADER, instruction.image_sha256())
                .body(())?;
            let mut prepare_stream = send_request.send_request(prepare_request).await?;
            prepare_stream.finish().await?;
            let prepare_response = prepare_stream.recv_response().await?;
            if prepare_response.status() != StatusCode::OK {
                return Err(format!(
                    "unexpected boot-image prepare status: {}",
                    prepare_response.status()
                )
                .into());
            }
            let prepare_body = collect_client_body(&mut prepare_stream).await?;
            let plan = BootImagePlanResponse::decode_grpc_frame(&prepare_body)
                .map_err(|error| format!("invalid boot-image plan response: {error:?}"))?;
            if plan.target() != instruction.target()
                || plan.image_bytes() != instruction.image_bytes()
                || plan.image_sha256() != instruction.image_sha256()
            {
                return Err("endpoint returned a mismatched boot-image plan".into());
            }
            println!(
                "PORTAL_BOOT_IMAGE=prepared path={} bytes={} sha256={}",
                image.path.display(),
                instruction.image_bytes(),
                instruction.image_sha256()
            );

            let write_action = ActionValidity::new(
                BOOT_IMAGE_ACTION_ID,
                3,
                rendezvous.session_nonce(),
                action_window.earliest_millis(),
                agreement.valid_until_shared_millis(),
            )?;
            let request = Request::builder()
                .method("POST")
                .uri(BOOT_IMAGE_URI)
                .header(CONTENT_TYPE, "application/octet-stream")
                .header(
                    SESSION_PROOF_HEADER,
                    channel.session_proof_hex(rendezvous.session_nonce(), "operator"),
                )
                .header(ACTION_ID_HEADER, write_action.action_id())
                .header(ACTION_SEQUENCE_HEADER, write_action.sequence().to_string())
                .header(
                    ACTION_NOT_BEFORE_HEADER,
                    write_action.not_before_millis().to_string(),
                )
                .header(
                    ACTION_EXPIRES_HEADER,
                    write_action.expires_at_millis().to_string(),
                )
                .header(BOOT_IMAGE_PLAN_HEADER, plan.plan_id())
                .header(BOOT_IMAGE_TARGET_HEADER, instruction.target())
                .header(BOOT_IMAGE_TARGET_MODEL_HEADER, target_identity.model())
                .header(BOOT_IMAGE_TARGET_SERIAL_HEADER, target_identity.serial())
                .header(
                    BOOT_IMAGE_TARGET_SIZE_HEADER,
                    target_identity.size_bytes().to_string(),
                )
                .header(
                    BOOT_IMAGE_BYTES_HEADER,
                    instruction.image_bytes().to_string(),
                )
                .header(BOOT_IMAGE_SHA256_HEADER, instruction.image_sha256())
                .body(())?;
            let mut stream = send_request.send_request(request).await?;
            let mut image_file = tokio_fs::File::open(&image.path).await?;
            let mut buffer = vec![0u8; 1024 * 1024];
            loop {
                let read = image_file.read(&mut buffer).await?;
                if read == 0 {
                    break;
                }
                stream
                    .send_data(Bytes::copy_from_slice(&buffer[..read]))
                    .await?;
            }
            stream.finish().await?;

            let response = stream.recv_response().await?;
            if response.status() != StatusCode::OK {
                return Err(format!("unexpected boot-image status: {}", response.status()).into());
            }
            let endpoint_proof = header_text(response.headers(), SESSION_PROOF_HEADER)?;
            if endpoint_proof != channel.session_proof_hex(rendezvous.session_nonce(), "endpoint") {
                return Err("endpoint boot-image proof was invalid".into());
            }
            if header_text(response.headers(), BOOT_IMAGE_RESULT_HEADER)? != "written" {
                return Err("endpoint did not report a completed boot-image write".into());
            }
            if header_u64(response.headers(), BOOT_IMAGE_BYTES_HEADER)? != instruction.image_bytes()
            {
                return Err("endpoint reported a different boot-image length".into());
            }
            if header_text(response.headers(), BOOT_IMAGE_SHA256_HEADER)?
                != instruction.image_sha256()
            {
                return Err("endpoint reported a different boot-image digest".into());
            }
            let _ = collect_client_body(&mut stream).await?;
            println!(
                "PORTAL_BOOT_IMAGE=written target={} bytes={} sha256={}",
                instruction.target(),
                instruction.image_bytes(),
                instruction.image_sha256()
            );
            if reboot {
                drop(stream);
                let reboot_action = ActionValidity::new(
                    REBOOT_ACTION_ID,
                    4,
                    rendezvous.session_nonce(),
                    action_window.earliest_millis(),
                    agreement.valid_until_shared_millis(),
                )?;
                let reboot_request = Request::builder()
                    .method("POST")
                    .uri(REBOOT_URI)
                    .header(CONTENT_TYPE, "application/grpc")
                    .header(
                        SESSION_PROOF_HEADER,
                        channel.session_proof_hex(rendezvous.session_nonce(), "operator"),
                    )
                    .header(ACTION_ID_HEADER, reboot_action.action_id())
                    .header(ACTION_SEQUENCE_HEADER, reboot_action.sequence().to_string())
                    .header(
                        ACTION_NOT_BEFORE_HEADER,
                        reboot_action.not_before_millis().to_string(),
                    )
                    .header(
                        ACTION_EXPIRES_HEADER,
                        reboot_action.expires_at_millis().to_string(),
                    )
                    .body(())?;
                let mut reboot_stream = send_request.send_request(reboot_request).await?;
                reboot_stream.finish().await?;
                let reboot_response = match reboot_stream.recv_response().await {
                    Ok(response) => response,
                    Err(error) if error.is_h3_no_error() => {
                        println!("PORTAL_REBOOT=scheduled");
                        println!("PORTAL_REBOOT_PIPE=closed");
                        return Ok::<(), Box<dyn Error + Send + Sync>>(());
                    }
                    Err(error) => return Err(error.into()),
                };
                if reboot_response.status() != StatusCode::OK {
                    return Err(
                        format!("unexpected reboot status: {}", reboot_response.status()).into(),
                    );
                }
                let reboot_body = collect_client_body(&mut reboot_stream).await?;
                let reboot_result = RebootResponse::decode_grpc_frame(&reboot_body)
                    .map_err(|error| format!("invalid reboot response: {error:?}"))?;
                if reboot_result.status() != "scheduled" {
                    return Err("endpoint did not schedule reboot".into());
                }
                println!("PORTAL_REBOOT=scheduled");
            }
        } else if let Some(output_path) = evidence_output {
            let request = Request::builder()
                .method("POST")
                .uri(EVIDENCE_URI)
                .header(CONTENT_TYPE, "application/grpc")
                .header(
                    SESSION_PROOF_HEADER,
                    channel.session_proof_hex(rendezvous.session_nonce(), "operator"),
                )
                .header(ACTION_ID_HEADER, action.action_id())
                .header(ACTION_SEQUENCE_HEADER, action.sequence().to_string())
                .header(
                    ACTION_NOT_BEFORE_HEADER,
                    action.not_before_millis().to_string(),
                )
                .header(
                    ACTION_EXPIRES_HEADER,
                    action.expires_at_millis().to_string(),
                )
                .body(())?;
            let mut stream = send_request.send_request(request).await?;
            stream.finish().await?;

            let response = stream.recv_response().await?;
            if response.status() != StatusCode::OK {
                return Err(format!("unexpected evidence status: {}", response.status()).into());
            }
            let endpoint_proof = header_text(response.headers(), SESSION_PROOF_HEADER)?;
            if endpoint_proof != channel.session_proof_hex(rendezvous.session_nonce(), "endpoint") {
                return Err("endpoint evidence proof was invalid".into());
            }
            let response_body = collect_client_body(&mut stream).await?;
            let evidence = EvidenceResponse::decode_grpc_frame(&response_body)
                .map_err(|error| format!("invalid evidence response: {error:?}"))?;
            let trailers = stream
                .recv_trailers()
                .await?
                .ok_or("missing evidence gRPC trailers")?;
            if trailers.get("grpc-status") != Some(&HeaderValue::from_static("0")) {
                return Err("evidence gRPC status was not successful".into());
            }
            write_evidence_report(output_path, &evidence).await?;
            println!(
                "PORTAL_EVIDENCE=written path={} platform={} entries={}",
                output_path.display(),
                evidence.platform(),
                evidence.entries().len()
            );
        } else if let Some(output_path) = screenshot_output {
            let request = Request::builder()
                .method("POST")
                .uri(FRAME_URI)
                .header(CONTENT_TYPE, "application/grpc")
                .header(
                    SESSION_PROOF_HEADER,
                    channel.session_proof_hex(rendezvous.session_nonce(), "operator"),
                )
                .header(ACTION_ID_HEADER, action.action_id())
                .header(ACTION_SEQUENCE_HEADER, action.sequence().to_string())
                .header(
                    ACTION_NOT_BEFORE_HEADER,
                    action.not_before_millis().to_string(),
                )
                .header(
                    ACTION_EXPIRES_HEADER,
                    action.expires_at_millis().to_string(),
                )
                .body(())?;
            let mut stream = send_request.send_request(request).await?;
            stream.finish().await?;

            let response = stream.recv_response().await?;
            if response.status() != StatusCode::OK {
                return Err(format!("unexpected frame status: {}", response.status()).into());
            }
            let endpoint_proof = header_text(response.headers(), SESSION_PROOF_HEADER)?;
            if endpoint_proof != channel.session_proof_hex(rendezvous.session_nonce(), "endpoint") {
                return Err("endpoint frame proof was invalid".into());
            }
            let response_body = collect_client_body(&mut stream).await?;
            let frame = FrameResponse::decode_grpc_frame(&response_body)
                .map_err(|error| format!("invalid frame response: {error:?}"))?;
            let trailers = stream
                .recv_trailers()
                .await?
                .ok_or("missing frame gRPC trailers")?;
            if trailers.get("grpc-status") != Some(&HeaderValue::from_static("0")) {
                return Err("frame gRPC status was not successful".into());
            }
            if frame.status() != "ok" {
                return Err(format!("frame capture unavailable: {}", frame.message()).into());
            }
            if frame.format() != "image/x-portable-pixmap" || frame.image().is_empty() {
                return Err("endpoint returned an invalid frame image".into());
            }
            write_frame_report(output_path, &frame).await?;
            println!(
                "PORTAL_FRAME=written path={} width={} height={} bytes={}",
                output_path.display(),
                frame.width(),
                frame.height(),
                frame.image().len()
            );
        } else {
            let request = Request::builder()
                .method("POST")
                .uri(SERVICE_PATH)
                .header(CONTENT_TYPE, "application/grpc")
                .header(
                    SESSION_PROOF_HEADER,
                    channel.session_proof_hex(rendezvous.session_nonce(), "operator"),
                )
                .header(ACTION_ID_HEADER, action.action_id())
                .header(ACTION_SEQUENCE_HEADER, action.sequence().to_string())
                .header(
                    ACTION_NOT_BEFORE_HEADER,
                    action.not_before_millis().to_string(),
                )
                .header(
                    ACTION_EXPIRES_HEADER,
                    action.expires_at_millis().to_string(),
                )
                .body(())?;
            let mut stream = send_request.send_request(request).await?;
            let request_message = PingRequest::new("hello from operator");
            stream
                .send_data(Bytes::from(request_message.encode_grpc_frame()))
                .await?;
            stream.finish().await?;

            let response = stream.recv_response().await?;
            if response.status() != StatusCode::OK {
                return Err(format!("unexpected HTTP/3 status: {}", response.status()).into());
            }
            let endpoint_proof = response
                .headers()
                .get(SESSION_PROOF_HEADER)
                .ok_or("missing endpoint session proof")?
                .to_str()?;
            if endpoint_proof != channel.session_proof_hex(rendezvous.session_nonce(), "endpoint") {
                return Err("endpoint session proof was invalid".into());
            }
            let response_body = collect_client_body(&mut stream).await?;
            let response_message = PingResponse::decode_grpc_frame(&response_body)
                .map_err(|error| format!("invalid Ping response: {error:?}"))?;
            let trailers = stream
                .recv_trailers()
                .await?
                .ok_or("missing gRPC trailers")?;
            if trailers.get("grpc-status") != Some(&HeaderValue::from_static("0")) {
                return Err("gRPC status was not successful".into());
            }
            println!("operator received: {}", response_message.message());
        }
        Ok::<(), Box<dyn Error + Send + Sync>>(())
    };

    let drive_handle = tokio::spawn(drive);
    let request_result = request.await;
    let drive_result = drive_handle.await?;
    request_result?;
    match drive_result {
        Ok(()) => {}
        Err(error) if error.is_h3_no_error() => {}
        Err(error) => return Err(error.into()),
    }
    endpoint.wait_idle().await;
    Ok(())
}
