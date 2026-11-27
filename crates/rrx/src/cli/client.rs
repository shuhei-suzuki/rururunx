//! Read-only discovery and single-operation control client. No Store or owner.
use super::{
    endpoint,
    transport::{self, ServiceIdentity},
};
use crate::runtime::control::{ControlAction, ControlRequest, ControlResponse};
use anyhow::{Result, ensure};
use std::path::Path;
use tokio::{io::BufReader, net::UnixStream};
use uuid::Uuid;

pub async fn request(state: &Path, action: ControlAction) -> Result<ControlResponse> {
    request_with_id(state, Uuid::new_v4(), action).await
}

pub async fn request_with_id(
    state: &Path,
    request_id: Uuid,
    action: ControlAction,
) -> Result<ControlResponse> {
    let (identity, connection) = endpoint::connect(state).await?;
    let (response, _) = request_on(
        connection,
        &identity,
        request_id,
        action,
        transport::RESPONSE_BYTES,
    )
    .await?;
    ensure!(
        !matches!(response, ControlResponse::Rejected { .. }),
        "Runtime control refused; state or scope may have changed"
    );
    Ok(response)
}

/// Send one request on the connection whose Hello has already been checked.
pub(crate) async fn request_on(
    mut connection: BufReader<UnixStream>,
    identity: &ServiceIdentity,
    request_id: Uuid,
    action: ControlAction,
    response_bytes: usize,
) -> Result<(ControlResponse, usize)> {
    let request = ControlRequest {
        request_id,
        instance: identity.instance.clone(),
        epoch: identity.epoch,
        action,
    };
    transport::send(connection.get_mut(), &request, transport::REQUEST_BYTES).await?;
    transport::receive_sized(&mut connection, transport::RESPONSE_BYTES, response_bytes).await
}
