//! iAP2 over the AirPlay control channel.
//!
//! CarPlay does not end the iAP2 session when it hands over to WiFi - it moves it. Once AirPlay is
//! up, iAP2 frames travel inside `iAPSendMessage` commands on the control channel, and the
//! accessory drops the Bluetooth link (the phone asks it to, with `disableBluetooth`). So the
//! `Connection reset by peer` on the RFCOMM channel a few seconds after the WiFi credentials is
//! the handover working; the control channel only *ends* if nobody picks it up here.
//!
//! This is a byte pipe, not a protocol: `Iap2` still owns framing, sequencing and acknowledgement.
//! One `iAPSendMessage` is not guaranteed to be one iAP2 frame, so the pipe is a stream and the
//! link layer re-frames it exactly as it does over RFCOMM - down to the iAP1 detect the accessory
//! opens with here too.

use catplay_carplay::carplay_tx::{AirPlayTransmitter, AirPlayTransmitterProxyRef};
use catplay_carplay::msg::{Command, CommandIApSendMessage};
use deku::prelude::*;
use iap2_proto::iap2::Iap2;
use iap2_proto::ops::control::{ControlMessage, ControlMessageId, ControlMessageSet, GetParam, Parameter, ParameterId};
use iap2_proto::packet::ControlByte;
use openssl::{bn::BigNum, ecdsa::EcdsaSig, md::Md, pkcs7::Pkcs7,
    pkey::{Id, PKey, Public}, pkey_ctx::PkeyCtx, rsa::Padding, x509::X509};
use tokio_util::sync::CancellationToken;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt, DuplexStream};
use tokio::sync::{mpsc, Notify};

/// How long catplay may take to hand an outgoing command to the accessory before we give up on it.
const SEND_TIMEOUT: Duration = Duration::from_secs(5);

/// Buffer for each direction of the pipe. Generous: iAP2 frames are small, and a stall here would
/// surface as a link-layer retransmit rather than backpressure the AirPlay event loop.
const PIPE_CAPACITY: usize = 64 * 1024;

/// The end of the tunnel an [`Iap2`] session runs on.
pub type TunnelStream = DuplexStream;

/// Wire an iAP2 byte pipe onto the AirPlay control channel.
///
/// Returns the stream to run a session on, and the sender that incoming `iAPSendMessage` payloads
/// must be pushed into - see [`Tunnel::deliver`].
pub fn open(tx: AirPlayTransmitterProxyRef) -> (TunnelStream, Tunnel) {
    let (ours, theirs) = tokio::io::duplex(PIPE_CAPACITY);
    let (inbound_tx, inbound_rx) = mpsc::channel::<Vec<u8>>(64);
    let used = Arc::new(Notify::new());
    tokio::spawn(pump(theirs, inbound_rx, tx));
    (
        ours,
        Tunnel {
            inbound: inbound_tx,
            used,
        },
    )
}

/// Handle for feeding the tunnel the payloads the accessory sends us.
#[derive(Clone)]
pub struct Tunnel {
    inbound: mpsc::Sender<Vec<u8>>,
    /// Fires the first time the accessory actually uses the channel - see `start_session`.
    used: Arc<Notify>,
}

impl Tunnel {
    /// Resolves once the accessory has sent something here. Nothing should attempt a link before
    /// that: accessories do not advertise the iAP channel, and starting a session against one that
    /// has not opened it just times out waiting for a SYN, mid AirPlay bring-up.
    pub fn when_used(&self) -> Arc<Notify> {
        self.used.clone()
    }

    /// Push one `iAPSendMessage` payload in. Dropping on a full channel is deliberate: the link
    /// layer retransmits, and blocking here would stall the whole AirPlay command handler.
    pub fn deliver(&self, data: Vec<u8>) {
        self.used.notify_one();
        if self.inbound.try_send(data).is_err() {
            tracing::warn!("iAP2 tunnel inbound full; dropping a frame");
        }
    }
}

/// Move bytes between the pipe and the AirPlay control channel until either end goes away.
async fn pump(
    mut pipe: DuplexStream,
    mut inbound: mpsc::Receiver<Vec<u8>>,
    tx: AirPlayTransmitterProxyRef,
) {
    let mut out = vec![0u8; 4096];
    loop {
        tokio::select! {
            // Ours -> accessory.
            read = pipe.read(&mut out) => match read {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    let cmd = Command::IApSendMessage(CommandIApSendMessage {
                        data: out[..n].to_vec().into(),
                    });
                    match tx.send_command_noresp(&cmd, SEND_TIMEOUT) {
                        Ok(response) => {
                            tracing::info!(bytes = n, "BMW TEST 05 iAP2 tunnel -> accessory (queued)");
                            // Do not block the byte pipe on RTSP; observe the response
                            // in a separate task, with the client's existing timeout.
                            let _response_task = tokio::spawn(async move {
                                match response.await {
                                    Ok(resp) if resp.status == catplay_carplay::rtsp_frame::HttpStatus::Ok => {
                                        tracing::info!(bytes = n, cseq = ?resp.cseq, "BMW TEST 07: iAP2 RTSP response OK");
                                    }
                                    Ok(resp) => tracing::warn!(bytes = n, status = ?resp.status, "BMW TEST 07: iAP2 RTSP response rejected"),
                                    Err(err) => tracing::warn!(bytes = n, ?err, "BMW TEST 07: iAP2 RTSP response failed"),
                                }
                            });
                        }
                        Err(e) => {
                            tracing::warn!(?e, "iAP2 tunnel send failed; closing");
                            break;
                        }
                    }
                }
            },
            // Accessory -> ours.
            frame = inbound.recv() => match frame {
                None => break,
                Some(data) => {
                    tracing::info!(bytes = data.len(), "BMW TEST 05 iAP2 tunnel <- accessory");
                    if pipe.write_all(&data).await.is_err() {
                        break;
                    }
                }
            },
        }
    }
    tracing::debug!("iAP2 tunnel closed");
}

/// Bring an iAP2 link up over the tunnel.
///
/// Identical to the Bluetooth path: the accessory opens here with the iAP1 detect, once a second
/// until it is echoed, before it will send a SYN. The link layer answers it, so there is nothing
/// transport-specific left to do.
pub async fn start_session(
    stream: TunnelStream,
    used: Arc<Notify>,
) -> eyre::Result<Iap2<TunnelStream>> {
    used.notified().await;
    tracing::info!("Accessory used the iAP tunnel; bringing iAP2 up over it");
    let iap2 = Iap2::start(stream).await?;
    tracing::info!("iAP2 tunnel link established");
    iap2.set_keepalive_enabled(true).await;
    tracing::info!("BMW TEST 06: iAP2 tunnel keepalive enabled");
    Ok(iap2)
}

/// Public certificate observed during the preceding Bluetooth session.
/// The certificate is a continuity pin, not a trusted Apple root.
pub(crate) struct TunnelPeer {
    pub name: String,
    pub certificate: Vec<u8>,
}

fn peer_key(certificate: &[u8]) -> eyre::Result<PKey<Public>> {
    if certificate.is_empty() || certificate.len() > 16384 {
        eyre::bail!("missing or oversized accessory certificate");
    }
    if let Ok(cert) = X509::from_der(certificate) {
        return Ok(cert.public_key()?);
    }
    let container = Pkcs7::from_der(certificate)?;
    let certs = container.signed().and_then(|signed| signed.certificates())
        .ok_or_else(|| eyre::eyre!("no certificates in PKCS7"))?;
    if certs.is_empty() || certs.len() > 16 {
        eyre::bail!("invalid certificate count");
    }
    // A PKCS7 chain may contain issuer certificates; select a unique leaf.
    // Do not assume the first certificate is the accessory's key.
    let subjects: Vec<_> = certs.iter().map(|c| c.subject_name().to_der())
        .collect::<Result<_, _>>()?;
    let issuers: Vec<_> = certs.iter().map(|c| c.issuer_name().to_der())
        .collect::<Result<_, _>>()?;
    let leaves: Vec<_> = certs.iter().enumerate().filter(|(i, _)| {
        !issuers.iter().enumerate().any(|(j, issuer)| *i != j && issuer == &subjects[*i])
    }).map(|(_, c)| c).collect();
    if leaves.len() != 1 {
        eyre::bail!("ambiguous accessory certificate chain");
    }
    Ok(leaves[0].public_key()?)
}

fn challenge_len(key: &PKey<Public>) -> eyre::Result<usize> {
    match key.id() {
        Id::EC => Ok(32),
        Id::RSA => Ok(20),
        _ => eyre::bail!("unsupported accessory key type"),
    }
}

// iAP2 challenge bytes are already a digest. Do not hash them again.
// EC signatures may be DER or the 64-byte r||s wire representation.
fn verify_proof(key: &PKey<Public>, digest: &[u8], signature: &[u8]) -> eyre::Result<bool> {
    if signature.is_empty() || digest.len() != challenge_len(key)? {
        return Ok(false);
    }
    match key.id() {
        Id::EC => {
            let ec = key.ec_key()?;
            if let Ok(sig) = EcdsaSig::from_der(signature) {
                if sig.verify(digest, &ec)? { return Ok(true); }
            }
            if signature.len() == 64 {
                let sig = EcdsaSig::from_private_components(
                    BigNum::from_slice(&signature[..32])?,
                    BigNum::from_slice(&signature[32..])?,
                )?;
                return Ok(sig.verify(digest, &ec)?);
            }
            Ok(false)
        }
        Id::RSA => {
            let mut ctx = PkeyCtx::new(key)?;
            ctx.verify_init()?;
            ctx.set_rsa_padding(Padding::PKCS1)?;
            ctx.set_signature_md(Md::sha1())?;
            Ok(ctx.verify(digest, signature).unwrap_or(false))
        }
        _ => Ok(false),
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Phase {
    Identification,
    Certificate { serial_seen: bool },
    Signature,
    Ready,
}

struct TunnelControl {
    phase: Phase,
    name: String,
    pinned_key: PKey<Public>,
    challenge: Vec<u8>,
    accepted: Vec<u16>,
    session_uuid: String,
}

impl TunnelControl {
    fn new(peer: TunnelPeer) -> eyre::Result<Self> {
        let pinned_key = peer_key(&peer.certificate)?;
        challenge_len(&pinned_key)?;
        let mut bytes = [0u8; 16];
        openssl::rand::rand_bytes(&mut bytes)?;
        bytes[6] = (bytes[6] & 15) | 0x40;
        bytes[8] = (bytes[8] & 63) | 0x80;
        Ok(Self {
            phase: Phase::Identification,
            name: peer.name,
            pinned_key,
            challenge: Vec::new(),
            accepted: Vec::new(),
            session_uuid: uuid::Uuid::from_bytes(bytes).to_string().to_uppercase(),
        })
    }

    fn accepts(&self, id: u16) -> bool {
        self.accepted.contains(&id)
    }

    fn updates(&self) -> Vec<ControlMessage> {
        let mut out = Vec::new();
        // Keep the existing Slipstream name and clock. Do not invent phone,
        // vehicle or navigation status. Optional messages require declaration.
        if self.accepts(0x4e0c) {
            out.push(ControlMessage::new(ControlMessageId::DeviceUUIDUpdate,
                vec![Parameter::new(ParameterId(0), self.session_uuid.as_str())]));
        }
        if self.accepts(0x4e09) {
            out.push(ControlMessage::device_information_update(&self.name));
        }
        let (secs, offset, dst) = crate::carplay_init::local_time();
        if self.accepts(0x4e0b) || self.accepted.is_empty() {
            out.push(ControlMessage::device_time_update(secs, offset, dst));
        }
        if self.accepts(0x4e0a) || self.accepted.is_empty() {
            out.push(ControlMessage::device_language_update("en"));
        }
        if self.accepts(0x4e0d) || self.accepted.is_empty() {
            out.push(ControlMessage::wireless_carplay_update(true));
        }
        out
    }

    fn handle(&mut self, msg: ControlMessage) -> eyre::Result<Vec<ControlMessage>> {
        use ControlMessageId::*;
        let id = msg.message_id;
        match (&self.phase, id) {
            (Phase::Identification, IdentificationInformation) => {
                self.accepted = msg.parameters
                    .get_param::<Vec<u16>>(ParameterId::MESSAGES_RECEIVED_FROM_DEVICE)
                    .unwrap_or_default();
                self.phase = Phase::Certificate { serial_seen: false };
                Ok(vec![ControlMessage::identification_accepted(),
                        ControlMessage::request_auth_certificate()])
            }
            (Phase::Certificate { serial_seen: false }, AccessoryAuthenticationSerialNumber) => {
                self.phase = Phase::Certificate { serial_seen: true };
                Ok(vec![ControlMessage::request_auth_certificate()])
            }
            (Phase::Certificate { .. }, AuthenticationCertificate) => {
                let cert = msg.parameters.get_param::<Vec<u8>>(ParameterId::AUTH_DATA)
                    .ok_or_else(|| eyre::eyre!("no certificate data"))?;
                let key = peer_key(&cert)?;
                if !key.public_eq(&self.pinned_key) {
                    eyre::bail!("WiFi accessory key differs from Bluetooth");
                }
                self.challenge = vec![0; challenge_len(&key)?];
                openssl::rand::rand_bytes(&mut self.challenge)?;
                self.phase = Phase::Signature;
                Ok(vec![ControlMessage::authentication_challenge(&self.challenge)])
            }
            (Phase::Signature, AuthenticationResponse) => {
                let signature = msg.parameters.get_param::<Vec<u8>>(ParameterId::AUTH_DATA)
                    .unwrap_or_default();
                if !verify_proof(&self.pinned_key, &self.challenge, &signature)? {
                    eyre::bail!("WiFi accessory signature did not verify");
                }
                self.challenge.clear();
                self.phase = Phase::Ready;
                let mut out = vec![ControlMessage::authentication_succeeded()];
                out.extend(self.updates());
                Ok(out)
            }
            (_, AuthenticationFailed | IdentificationRejected | CancelIdentification) => {
                eyre::bail!("accessory refused tunnel control negotiation: {id:?}");
            }
            (Phase::Ready, StartNowPlayingUpdates) => {
                Ok(vec![ControlMessage::now_playing_update()])
            }
            // No WiFi credential re-request, fabricated authentication success,
            // or guessed replies to unsupported subscriptions.
            _ => {
                tracing::info!(?id, phase=?self.phase, "BMW TEST 10: no control response for message");
                Ok(Vec::new())
            }
        }
    }
}

/// Metadata only: preserve every top-level parameter occurrence in wire order.
/// Do not decode or log its payload (it may contain private call/contact data).
fn telephony_subscription_fields(msg: &ControlMessage) -> Option<(u16, Vec<(u16,usize)>)> {
    let opcode=match msg.message_id {
        ControlMessageId::StartCallStateUpdates=>0x4154,
        ControlMessageId::StartCommunicationsUpdates=>0x4157,
        _=>return None,
    };
    Some((opcode,msg.parameters.iter().map(|p|(p.id.0,p.data.len())).collect()))
}
/// TEST 27R: explicitly synthetic idle fixture, for a parked test with no active calls.
/// A subscription requests fields, not an obligation to invent every optional value.
#[cfg(test)]
fn telephony_test_reply(msg: &ControlMessage) -> Option<ControlMessage> {
    use ControlMessageId::*;
    let (expected, reply_id, reply_fields): (&[u16], _, &[u16]) = match msg.message_id {
        StartCallStateUpdates => (&[0,1,2,3,4,6,7,8,9,10,11], CallStateUpdate, &[2]),
        StartCommunicationsUpdates => (&[0,1,2,4,5,6,7,8,9,10,11,12,13,14,15,16,17],
            CommunicationsUpdate, &[6,7,8,10,12,13,14,15,16,17]),
        _ => return None,
    };
    let (_, fields) = telephony_subscription_fields(msg)?;
    if fields.len() != expected.len() ||
        !expected.iter().all(|id| fields.contains(&(*id, 0))) {
        tracing::warn!(id=?msg.message_id, "BMW TEST 27R: unexpected telephony subscription; no fixture sent");
        return None;
    }
    // CallState: Status=Disconnected. Communications: no supported call controls,
    // no FaceTime, no active calls. Omit unknown radio, SIM, carrier, mute,
    // airplane mode and voicemail status; no real phone state integration yet.
    Some(ControlMessage::new(reply_id, reply_fields.iter()
        .map(|&id| Parameter::new(ParameterId(id), 0u8)).collect()))
}

fn log_telephony_diagnostics(msg:&ControlMessage) {
    if let Some((opcode,fields))=telephony_subscription_fields(msg) {
        tracing::info!(message_id=opcode, name=?msg.message_id, parameter_count=fields.len(),
            "BMW TEST 27R: iAP2 telephony subscription RX");
        for (index,(parameter_id,data_length)) in fields.into_iter().enumerate() {
            tracing::info!(message_id=opcode,index,parameter_id,data_length,
                "BMW TEST 27: iAP2 telephony parameter");
        }
    }
    if msg.message_id==ControlMessageId::IdentificationInformation {
        let ids=msg.parameters.get_param::<Vec<u16>>(ParameterId::MESSAGES_RECEIVED_FROM_DEVICE);
        tracing::info!(received_list_valid=ids.is_some(),
            call_state_update_0x4155=ids.as_ref().map(|v|v.contains(&0x4155)),
            communications_update_0x4158=ids.as_ref().map(|v|v.contains(&0x4158)),
            "BMW TEST 27: iAP2 MESSAGES_RECEIVED_FROM_DEVICE telephony support");
    }
}

async fn send_control<S>(iap2: &Iap2<S>, message: ControlMessage) -> eyre::Result<()>
where S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send,
{
    let id = message.message_id;
    let payload = message.to_bytes()?;
    let session_id = iap2.control_session_id().await?;
    iap2.send_packet(ControlByte::with_ack(), session_id, payload).await?;
    tracing::info!(?id, "BMW TEST 10: tunnel control queued");
    Ok(())
}

/// Reuse the existing link layer, but actively negotiate the control session
/// on BMW once the accessory has opened its WiFi tunnel.
pub(crate) async fn run<S>(iap2: Iap2<S>, peer: Option<TunnelPeer>, ready: CancellationToken,
    feed: Option<crate::now_playing::Feed>, metadata_gate: CancellationToken,
    telephony: Option<crate::telephony::Feed>)
where S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send,
{
    let mut control = match peer {
        Some(peer) => match TunnelControl::new(peer) {
            Ok(control) => Some(control),
            Err(err) => {
                tracing::warn!(?err, "BMW TEST 10: no usable Bluetooth certificate pin; tunnel passive");
                None
            }
        },
        None => None,
    };
    if control.is_some() {
        if let Err(err) = send_control(&iap2, ControlMessage::start_identification()).await {
            tracing::warn!(?err, "BMW TEST 10: start identification failed");
            return;
        }
    }
    let session_id = iap2.control_session_id().await.ok();
    let mut subscription = crate::now_playing::Subscription::default();
    let mut metadata_failed = false;
    let mut phone_subscription = crate::telephony::Subscription::default();
    let mut phone_failed = false;
    let mut phone_tick = tokio::time::interval(Duration::from_millis(500));
    phone_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut metadata_tick = tokio::time::interval(Duration::from_secs(2));
    metadata_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        tokio::select! {
            received = iap2.receive_packet() => match received {
                Ok(packet) => {
                    if packet.header.control.syn {
                        tracing::warn!("Accessory re-sent SYN on the tunnel; ending");
                        return;
                    }
                    if Some(packet.header.session_id) != session_id {
                        tracing::info!(session=packet.header.session_id, bytes=packet.payload.len(), "iAP2 tunnel: non-control data");
                        continue;
                    }
                    let Ok((_, messages)) = ControlMessageSet::from_bytes((&packet.payload, 0)) else {
                        tracing::warn!(bytes=packet.payload.len(), "BMW TEST 10: malformed tunnel control payload");
                        continue;
                    };
                    for msg in messages.messages {
                        tracing::info!(id=?msg.message_id, params=msg.parameters.len(), "BMW TEST 10: tunnel control received");
                        log_telephony_diagnostics(&msg);
                        let Some(state) = control.as_mut() else { continue };
                        let already_ready = state.phase == Phase::Ready;
                        if already_ready && matches!(msg.message_id,
                            ControlMessageId::StartCallStateUpdates | ControlMessageId::StopCallStateUpdates |
                            ControlMessageId::StartCommunicationsUpdates | ControlMessageId::StopCommunicationsUpdates) {
                            let valid = phone_subscription.receive(&msg, state.accepts(0x4155), state.accepts(0x4158));
                            tracing::info!(id=?msg.message_id, valid, "BMW TEST 28: telephony subscription");
                            continue;
                        }
                        if already_ready && matches!(msg.message_id,
                            ControlMessageId::InitiateCall | ControlMessageId::AcceptCall | ControlMessageId::EndCall |
                            ControlMessageId::SwapCalls | ControlMessageId::MergeCalls | ControlMessageId::HoldStatusUpdate |
                            ControlMessageId::MuteStatusUpdate | ControlMessageId::SendDTMF) {
                            // No authorized per-call binding yet. Never execute against an unknown call.
                            tracing::info!(id=?msg.message_id, params=msg.parameters.len(),
                                "BMW TEST 28: call control unavailable; no action executed");
                            continue;
                        }
                        if already_ready && feed.is_some() && matches!(msg.message_id,
                            ControlMessageId::StartNowPlayingUpdates | ControlMessageId::StopNowPlayingUpdates) {
                            // Inspect only the requested field IDs and lengths, never song text.
                            let groups: Vec<_> = msg.parameters.iter()
                                .map(|p| (p.id.0, p.data.len(), p.data.iter().take(128).copied().collect::<Vec<_>>()))
                                .collect();
                            let valid = subscription.receive(&msg);
                            tracing::info!(?groups, valid, "BMW TEST 13B: accessory playback subscription");
                        }
                        let replies = match state.handle(msg) {
                            Ok(replies) => replies,
                            Err(err) => {
                                tracing::warn!(?err, "BMW TEST 10: tunnel control failed; no auth success sent");
                                return;
                            }
                        };
                        for reply in replies {
                            if let Err(err) = send_control(&iap2, reply).await {
                                tracing::warn!(?err, "BMW TEST 10: control send failed");
                                return;
                            }
                        }
                        if !already_ready && state.phase == Phase::Ready {
                            tracing::info!("BMW TEST 10: WiFi peer proof verified; initial control updates queued");
                            ready.cancel();
                        }
                    }
                }
                Err(e) => {
                    tracing::warn!(?e, "iAP2 tunnel link ended");
                    return;
                }
            },
            () = iap2.wait_for_link_work() => {},
            _ = phone_tick.tick(), if telephony.is_some() && !phone_failed => {
                let snapshot = telephony.as_ref().and_then(|f| f.recent());
                for message in phone_subscription.updates(snapshot.as_ref()) {
                    let id = message.message_id;
                    let fields: Vec<_> = message.parameters.iter().map(|p| (p.id.0, p.data.len())).collect();
                    match tokio::time::timeout(Duration::from_secs(1), send_control(&iap2, message)).await {
                        Ok(Ok(())) => tracing::info!(?id, ?fields,
                            "BMW TEST 28: observed telephony update queued; acceptance unconfirmed"),
                        _ => {
                            phone_failed = true;
                            tracing::warn!("BMW TEST 28: telephony send failed; updates disabled for session");
                            break;
                        }
                    }
                }
            }
            _ = metadata_tick.tick(), if feed.is_some() && metadata_gate.is_cancelled() && !metadata_failed => {
                if let Some(snapshot) = feed.as_ref().and_then(|f| f.recent()) {
                    if let Some(message) = subscription.update(&snapshot) {
                        let group_count=message.parameters.len();
                        let result=tokio::time::timeout(Duration::from_secs(1), send_control(&iap2,message)).await;
                        match result {
                            Ok(Ok(())) => tracing::info!(?snapshot.playback, group_count,
                                "BMW TEST 13B: subscribed playback metadata queued"),
                            _ => {
                                metadata_failed=true;
                                tracing::warn!("BMW TEST 13B: metadata send failed; updates disabled for session");
                            }
                        }
                    }
                }
            }
        }
        if let Err(e) = iap2.maintain().await {
            tracing::warn!(?e, "iAP2 tunnel maintenance failed");
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use openssl::{ec::{EcGroup, EcKey}, nid::Nid, rsa::Rsa, x509::X509NameBuilder,
        asn1::Asn1Time, hash::MessageDigest, pkey::Private};

    fn certificate(key: &PKey<Private>) -> Vec<u8> {
        let mut name = X509NameBuilder::new().unwrap();
        name.append_entry_by_text("CN", "TEST 10 synthetic accessory").unwrap();
        let name = name.build();
        let mut cert = X509::builder().unwrap();
        cert.set_version(2).unwrap();
        cert.set_subject_name(&name).unwrap();
        cert.set_issuer_name(&name).unwrap();
        cert.set_pubkey(key).unwrap();
        cert.set_not_before(&Asn1Time::days_from_now(0).unwrap()).unwrap();
        cert.set_not_after(&Asn1Time::days_from_now(1).unwrap()).unwrap();
        cert.sign(key, MessageDigest::sha256()).unwrap();
        cert.build().to_der().unwrap()
    }

    fn ec_key() -> PKey<Private> {
        PKey::from_ec_key(EcKey::generate(&EcGroup::from_curve_name(Nid::X9_62_PRIME256V1).unwrap()).unwrap()).unwrap()
    }

    fn data(id: ControlMessageId, bytes: &[u8]) -> ControlMessage {
        ControlMessage::new(id, vec![Parameter::new(ParameterId::AUTH_DATA, bytes)])
    }

    #[test]
    fn bmw27_telephony_diagnostics_preserve_all_ids_lengths_and_no_reply() {
        use ControlMessageId::*;
        let key=ec_key();
        let mut state=TunnelControl::new(TunnelPeer{name:"TEST".into(),certificate:certificate(&key)}).unwrap();
        state.phase=Phase::Ready;
        // Synthetic fields only; real BMW IDs are not known until capture.
        for (opcode,id,count) in [(0x4154,StartCallStateUpdates,11usize),(0x4157,StartCommunicationsUpdates,17usize)] {
            let parameters=(0..count).map(|i|Parameter::new(ParameterId((i%5) as u16),vec![0xa5; i].as_slice())).collect();
            let msg=ControlMessage::new(id,parameters);
            let bytes=msg.to_bytes().unwrap();
            let (_,decoded)=ControlMessage::from_bytes((&bytes,0)).unwrap();
            let (actual,fields)=telephony_subscription_fields(&decoded).unwrap();
            assert_eq!(actual,opcode);
            assert_eq!(fields,(0..count).map(|i|((i%5) as u16,i)).collect::<Vec<_>>());
            assert!(state.handle(decoded).unwrap().is_empty());
        }
        let info=ControlMessage::new(IdentificationInformation,vec![Parameter::new(
            ParameterId::MESSAGES_RECEIVED_FROM_DEVICE,&[0x41u8,0x55,0x41,0x58][..])]);
        let ids=info.parameters.get_param::<Vec<u16>>(ParameterId::MESSAGES_RECEIVED_FROM_DEVICE).unwrap();
        assert!(ids.contains(&0x4155)&&ids.contains(&0x4158));
        assert!(telephony_subscription_fields(&info).is_none());
    }

    #[test]
    fn bmw27r_idle_fixture_requires_ready_peer_and_exact_subscription() {
        use ControlMessageId::*;
        let key = ec_key();
        let mut state = TunnelControl::new(TunnelPeer {
            name: "TEST".into(), certificate: certificate(&key),
        }).unwrap();
        let subscription = |id, fields: &[u16]| ControlMessage::new(id, fields.iter()
            .map(|&id| Parameter::new(ParameterId(id), &[] as &[u8])).collect());
        let calls = [0,1,2,3,4,6,7,8,9,10,11];
        let communications = [0,1,2,4,5,6,7,8,9,10,11,12,13,14,15,16,17];
        assert!(state.handle(subscription(StartCallStateUpdates, &calls)).unwrap().is_empty());
        state.phase = Phase::Ready;
        assert!(state.handle(subscription(StartCallStateUpdates, &calls)).unwrap().is_empty());
        state.accepted = vec![0x4155, 0x4158];
        for (request, fields, response, expected) in [
            (StartCallStateUpdates, &calls[..], CallStateUpdate, &[2u16][..]),
            (StartCommunicationsUpdates, &communications[..], CommunicationsUpdate,
                &[6u16,7,8,10,12,13,14,15,16,17][..]),
        ] {
            // Keep TEST27R wire fixture regression, but fixture is not reachable in production.
            assert!(state.handle(subscription(request, fields)).unwrap().is_empty());
            let replies: Vec<_> = telephony_test_reply(&subscription(request, fields)).into_iter().collect();
            assert_eq!(replies.len(), 1);
            let bytes = replies[0].to_bytes().unwrap();
            let (_, decoded) = ControlMessage::from_bytes((&bytes,0)).unwrap();
            assert_eq!(decoded.message_id, response);
            assert_eq!(decoded.parameters.iter().map(|p| p.id.0).collect::<Vec<_>>(), expected);
            assert!(decoded.parameters.iter().all(|p| p.data.as_slice() == &[0u8]));
        }
        let mut malformed = calls;
        malformed[0] = 2; // duplicate, missing ID 0
        assert!(state.handle(subscription(StartCallStateUpdates, &malformed)).unwrap().is_empty());
        assert!(telephony_test_reply(&subscription(StartCallStateUpdates, &malformed)).is_none());
        assert!(state.handle(subscription(StopCallStateUpdates, &[])).unwrap().is_empty());
        assert!(state.handle(subscription(StopCommunicationsUpdates, &[])).unwrap().is_empty());
    }

    #[test]
    fn bmw_test10_control_requires_peer_proof() {
        use ControlMessageId::*;
        let key = ec_key();
        let cert = certificate(&key);
        let mut state = TunnelControl::new(TunnelPeer { name:"TEST".into(), certificate:cert.clone() }).unwrap();
        assert!(state.handle(data(AuthenticationResponse, &[1;64])).unwrap().is_empty());
        let reply = state.handle(ControlMessage::new(IdentificationInformation, vec![])).unwrap();
        assert_eq!(reply.iter().map(|r|r.message_id).collect::<Vec<_>>(),
            vec![IdentificationAccepted, RequestAuthenticationCertificate]);
        let wrong_cert = certificate(&ec_key());
        assert!(state.handle(data(AuthenticationCertificate,&wrong_cert)).is_err());
        let reply = state.handle(data(AuthenticationCertificate,&cert)).unwrap();
        assert_eq!(reply[0].message_id, RequestAuthenticationChallengeResponse);
        assert_eq!(state.challenge.len(),32);
        assert!(state.handle(data(AuthenticationResponse,&[])).is_err());
        let wrong = EcdsaSig::sign(&[42;32],&key.ec_key().unwrap()).unwrap().to_der().unwrap();
        assert!(state.handle(data(AuthenticationResponse,&wrong)).is_err());
        let sig = EcdsaSig::sign(&state.challenge,&key.ec_key().unwrap()).unwrap();
        let mut raw = vec![0u8;64];
        let r = sig.r().to_vec();
        let s = sig.s().to_vec();
        raw[32-r.len()..32].copy_from_slice(&r);
        raw[64-s.len()..].copy_from_slice(&s);
        let reply = state.handle(data(AuthenticationResponse,&raw)).unwrap();
        assert_eq!(reply[0].message_id, AuthenticationSucceeded);
        assert_eq!(state.phase, Phase::Ready);
        assert!(!reply.iter().any(|r| r.message_id == RequestAccessoryWiFiConfigurationInformation));
        for message in reply {
            let encoded=message.to_bytes().unwrap();
            let (_, decoded)=ControlMessage::from_bytes((&encoded,0)).unwrap();
            assert_eq!(decoded.message_id,message.message_id);
        }
        eprintln!("BMW TEST 10: control negotiation, key pin and negative proof cases passed");
    }

    #[test]
    fn bmw_test10_rsa_prehashed_proof() {
        let key = PKey::from_rsa(Rsa::generate(2048).unwrap()).unwrap();
        let public = peer_key(&certificate(&key)).unwrap();
        let digest = [7u8;20];
        let mut signer = PkeyCtx::new(&key).unwrap();
        signer.sign_init().unwrap();
        signer.set_rsa_padding(Padding::PKCS1).unwrap();
        signer.set_signature_md(Md::sha1()).unwrap();
        let mut signature=Vec::new();
        signer.sign_to_vec(&digest,&mut signature).unwrap();
        assert!(verify_proof(&public,&digest,&signature).unwrap());
        assert!(!verify_proof(&public,&[8;20],&signature).unwrap());
        eprintln!("BMW TEST 10: RSA prehashed challenge proof passed");
    }
}
