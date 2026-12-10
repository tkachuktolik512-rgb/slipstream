#!/usr/bin/env python3
"""BMW TEST 03: guarded CatPlay diagnostics, retaining the TEST 02 interval."""
import os
import subprocess
from pathlib import Path

REV = "0f3262c2d17c9581ed2bea422d30e938ee25deab"
REL = "carplay/catplay_carplay/src"
root = Path(os.environ["CARGO_HOME"]) / "git" / "checkouts"
matches = []
for checkout in root.glob("catplay-*/*"):
    if not (checkout / REL / "keep_alive/keep_alive_client.rs").is_file():
        continue
    rev = subprocess.check_output(
        ["git", "-C", str(checkout), "rev-parse", "HEAD"], text=True
    ).strip()
    if rev == REV:
        matches.append(checkout / REL)
if len(matches) != 1:
    raise SystemExit(f"Expected one CatPlay checkout at {REV}; got {matches!r}")
base = matches[0]

def patch(rel, pairs):
    path = base / rel
    source = path.read_text()
    for old, new in pairs:
        if source.count(old) != 1:
            raise SystemExit(f"Unexpected CatPlay implementation: {rel}: {old!r}")
        source = source.replace(old, new)
    path.write_text(source)
    print(f"Patched {rel}")

patch("keep_alive/keep_alive_client.rs", [
    ("const PING_INTERVAL: Duration = Duration::from_millis(10000);",
     "const PING_INTERVAL: Duration = Duration::from_millis(3000);"),
    ('Ok(_) => {\n            }',
     'Ok(_) => {\n                log::info!("BMW TEST 03 UDP ping sent");\n            }'),
    ('debug!("Failed to send keep alive ping: {err:?}");',
     'log::warn!("BMW TEST 03 UDP ping failed: {err:?}");'),
    ('self.start.replace(Instant::now());',
     'self.start.replace(Instant::now());\n        log::info!("BMW TEST 03 UDP keepalive connected to {peer}");'),
    ('self.send_ping(peer);\n            }',
     'self.send_ping(peer);\n            } else {\n                log::warn!("BMW TEST 03 UDP ping skipped: no peer");\n            }'),
])
patch("carplay_tx/transmitter_impl.rs", [
    ('debug!("Sending /feedback");',
     'info!("BMW TEST 03 RTSP feedback request");'),
    ('Ok(None) => trace!("Received /feedback without payload"),',
     'Ok(None) => info!("BMW TEST 03 RTSP feedback OK (empty)"),'),
    ('Ok(Some(payload)) => self.handle_feedback_payload(payload),',
     'Ok(Some(payload)) => {\n                info!("BMW TEST 03 RTSP feedback OK (payload)");\n                self.handle_feedback_payload(payload);\n            },'),
    ('if self.is_idle().await {\n            return Ok(());\n        }',
     'if self.is_idle().await {\n            info!("BMW TEST 03 RTSP feedback skipped: idle");\n            return Ok(());\n        }'),
])
patch("clock/timing_server.rs", [
    ('let _ = sink.send(&resp);',
     'match sink.send(&resp) {\n                Ok(_) => log::info!("BMW TEST 03 timing reply sent"),\n                Err(err) => log::warn!("BMW TEST 03 timing reply failed: {err:?}"),\n            }'),
])
patch("carplay_tx/transmitter.rs", [
    ('let mut keep_alive_ip = peer_ip;',
     'info!("BMW TEST 03 negotiated UDP ports: timing={} keepalive={:?}", resp.timing_port, resp.keep_alive_port);\n        let mut keep_alive_ip = peer_ip;'),
])
patch("screen/tx/screen_tx_session.rs", [
    ('sink.write(ScreenFrame::keep_alive_with_stats(&stats))?;',
     'sink.write(ScreenFrame::keep_alive())?;\n            log::info!("BMW TEST 04 legacy screen keepalive queued: {} frames", stats.sent_frames_avg);'),
])
patch("screen/tx/screen_tx_session.rs", [
    ('warn!("Flushing video frame pts={:?} keyframe={}", frame.pts, frame.is_known_keyframe());',
     'debug!("Flushing video frame pts={:?} keyframe={}", frame.pts, frame.is_known_keyframe());'),
    ('debug!("Writing AVCC config now");',
     'log::info!("BMW TEST 05 writing AVCC config");'),
])
patch("screen/tx/screen_tx_session.rs", [
    ("    keep_alive_interval: Duration,\n    last_keepalive: Instant,",
     "    keep_alive_interval: Duration,\n    keep_alive_stats: bool,\n    last_keepalive: Instant,"),
    ("            keep_alive_interval,\n            last_keepalive: Instant::now(),",
     "            keep_alive_interval,\n            keep_alive_stats: true,\n            last_keepalive: Instant::now(),"),
    ("    fn close(&mut self) {",
     "    pub fn set_keep_alive_stats(&mut self, enabled: bool) {\n        self.keep_alive_stats = enabled;\n    }\n\n    fn close(&mut self) {"),
    ("sink.write(ScreenFrame::keep_alive())?;\n            log::info!(\"BMW TEST 04 legacy screen keepalive queued: {} frames\", stats.sent_frames_avg);",
     "if self.keep_alive_stats {\n                sink.write(ScreenFrame::keep_alive_with_stats(&stats))?;\n                log::info!(\"BMW TEST 07 screen stats keepalive queued: {} frames\", stats.sent_frames_avg);\n            } else {\n                sink.write(ScreenFrame::keep_alive())?;\n                log::info!(\"BMW TEST 04 legacy screen keepalive queued: {} frames\", stats.sent_frames_avg);\n            }"),
])
patch("carplay_tx/transmitter_impl.rs", [
    ("let (session, sink) = ScreenTransmitSession::new(",
     "let (mut session, sink) = ScreenTransmitSession::new("),
    ("        let display_uuid = display.uuid.clone();",
     "        let display_uuid = display.uuid.clone();\n        let stats = self.streams.info.as_ref().map(|info| info.keep_alive_send_stats_as_body).unwrap_or(true);\n        session.set_keep_alive_stats(stats);\n        info!(\"BMW TEST 07 screen keepalive stats advertised: {stats}\");"),
    ("            player_pair,\n        )\n        .unwrap();",
     "            player_pair,\n        )?;"),
])
patch("rtp/record/rtp_session_tx.rs", [
    ("    recorder_sink: Option<AudioRecorderBox<E::Sample>>,",
     "    recorder_sink: Option<AudioRecorderBox<E::Sample>>,\n    sent_packets: u64,"),
    ("            recorder_sink: Some(recoder),",
     "            recorder_sink: Some(recoder),\n            sent_packets: 0,"),
    ("            let ret = recorder.drain(move |batch| {",
     "            let sent_packets = &mut self.sent_packets;\n            let ret = recorder.drain(move |batch| {"),
    ("                    Ok(n) if n < packets_prepared => warn!(\"Lost some outgoing RTP packets from batch: sent {n}/{packets_prepared}\"),\n                    Err(err) => warn!(\"Lost outgoing RTP packets due to UDP error: {err}\"),\n                    _ => trace!(\"Sent {packets_prepared} RTP packets\"),",
     "                    Ok(n) => {\n                        if n < packets_prepared {\n                            warn!(\"Lost some outgoing RTP packets from batch: sent {n}/{packets_prepared}\");\n                        }\n                        let previous = *sent_packets;\n                        *sent_packets += n as u64;\n                        if n > 0 && (previous == 0 || previous / 128 != *sent_packets / 128) {\n                            log::info!(\"BMW TEST 07 RTP audio packets sent: {}\", *sent_packets);\n                        }\n                    }\n                    Err(err) => warn!(\"Lost outgoing RTP packets due to UDP error: {err}\"),"),
])
print(f"BMW TEST 07 negotiated keepalive and RTP diagnostics applied to {REV}")


# FDK 0.8.0 is already a locked dependency. Expose granule length so ELD
# matches the 480-sample AirPlay configuration, rather than FDK's default 512.
fdk_paths = list((Path(os.environ["CARGO_HOME"]) / "registry" / "src").glob("*/fdk-aac-0.8.0/src/enc.rs"))
if len(fdk_paths) != 1:
    raise SystemExit(f"Expected one fdk-aac 0.8.0 source, got {fdk_paths!r}")
fdk = fdk_paths[0]
src = fdk.read_text()
for old, new in [
    ('pub fn new(params: EncoderParams) -> Result<Self, EncoderError> {',
     'pub fn new(params: EncoderParams) -> Result<Self, EncoderError> {\n        Self::new_with_granule_length(params, None)\n    }\n\n    pub fn new_with_granule_length(params: EncoderParams, granule: Option<u32>) -> Result<Self, EncoderError> {'),
    ('            // call encode once with all null params according to docs',
     '            if let Some(length) = granule {\n                check(sys::aacEncoder_SetParam(handle.ptr, sys::AACENC_PARAM_AACENC_GRANULE_LENGTH, length))?;\n            }\n\n            // call encode once with all null params according to docs'),
    ('let mut input_buf_size: c_int = input_len as c_int;',
     'let mut input_buf_size: c_int = input_len.saturating_mul(mem::size_of::<i16>() as i32);'),
]:
    if src.count(old) != 1:
        raise SystemExit(f"Unexpected FDK wrapper: {old!r}")
    src = src.replace(old, new)
fdk.write_text(src)
print("Patched FDK granule length and byte count")

audio = base.parent.parent / "catplay_audio" / "src" / "codec"
# base = .../carplay/catplay_carplay/src
assert (audio / "aac" / "aac_encoder.rs").is_file(), audio
encoder = audio / "aac" / "aac_encoder.rs"
if encoder.read_text().strip():
    raise SystemExit("Expected empty CatPlay AAC encoder")
encoder.write_text(r'''
use crate::{AudioCodec, AudioStreamBasicDescription,
    codec::{AudioEncoder, AudioEncoderFactory}};
use fdk_aac::enc::{AudioObjectType, BitRate, ChannelMode, Encoder, EncoderParams, Transport};

#[derive(thiserror::Error, Debug, Clone)]
#[error("AAC encoder: {0}")]
pub struct AacEncodeError(pub String);

pub struct AacEncoder {
    inner: Encoder,
    input: AudioStreamBasicDescription,
    output: AudioStreamBasicDescription,
}
impl AudioEncoderFactory for AacEncoder {
    type Error = AacEncodeError;
    fn new(input: AudioStreamBasicDescription, output: AudioStreamBasicDescription)
        -> Result<Self, Self::Error>
    {
        let eld = match output.format {
            AudioCodec::Mpeg4AacEld => true,
            AudioCodec::Mpeg4Aac => false,
            _ => return Err(AacEncodeError("not AAC".into())),
        };
        let channels = output.channels_per_frame;
        if input.format != AudioCodec::LinearPcm || input.bits_per_channel != 16
            || input.sample_rate != output.sample_rate
            || input.channels_per_frame != channels || !matches!(channels, 1 | 2)
        {
            return Err(AacEncodeError("invalid PCM input geometry".into()));
        }
        let params = EncoderParams {
            bit_rate: BitRate::Cbr(if channels == 1 { 32000 } else if eld { 96000 } else { 128000 }),
            sample_rate: output.sample_rate,
            transport: Transport::Raw,
            channels: if channels == 1 { ChannelMode::Mono } else { ChannelMode::Stereo },
            audio_object_type: if eld { AudioObjectType::Mpeg4EnhancedLowDelay }
                else { AudioObjectType::Mpeg4LowComplexity },
        };
        let inner = Encoder::new_with_granule_length(params, if eld { Some(480) } else { None })
            .map_err(|e| AacEncodeError(e.to_string()))?;
        let info = inner.info().map_err(|e| AacEncodeError(e.to_string()))?;
        if info.frameLength != output.frames_per_packet {
            return Err(AacEncodeError(format!("frame length {} != {}", info.frameLength, output.frames_per_packet)));
        }
        // Prime only with digital silence; the test's first live packet must
        // contain a complete access unit rather than an encoder-delay hole.
        let zeros = vec![0i16; (output.frames_per_packet * channels) as usize];
        let mut scratch = vec![0u8; (info.maxOutBufBytes as usize).max(4096)];
        let mut ready = false;
        for _ in 0..8 {
            let frame = inner.encode(&zeros, &mut scratch)
                .map_err(|e| AacEncodeError(e.to_string()))?;
            if frame.input_consumed != zeros.len() {
                return Err(AacEncodeError("partial PCM consumption during priming".into()));
            }
            if frame.output_size > 0 { ready = true; break; }
        }
        if !ready { return Err(AacEncodeError("no AAC access unit after priming".into())); }
        log::info!("BMW TEST 08 AAC encoder ready: {} Hz {} ch {} samples", output.sample_rate, channels, info.frameLength);
        Ok(Self { inner, input, output })
    }
}
impl AudioEncoder for AacEncoder {
    type Error = AacEncodeError;
    type Sample = i16;
    fn input_type(&self) -> AudioStreamBasicDescription { self.input }
    fn output_type(&self) -> AudioStreamBasicDescription { self.output }
    fn encode(&mut self, samples: &[i16], output: &mut [u8]) -> Result<(usize, usize), Self::Error> {
        let expected = (self.output.frames_per_packet * self.output.channels_per_frame) as usize;
        if samples.len() != expected { return Err(AacEncodeError("wrong PCM frame size".into())); }
        let info = self.inner.encode(samples, output).map_err(|e| AacEncodeError(e.to_string()))?;
        if info.input_consumed != expected || info.output_size == 0 {
            return Err(AacEncodeError("incomplete AAC access unit".into()));
        }
        Ok((info.output_size, info.input_consumed))
    }
}
''')
def audio_patch(rel, pairs):
    path = audio / rel
    src = path.read_text()
    for old, new in pairs:
        if src.count(old) != 1:
            raise SystemExit(f"Unexpected audio source {rel}: {old!r}")
        src = src.replace(old, new)
    path.write_text(src)
audio_patch("aac/mod.rs", [
    ("pub use aac_decoder::*;", "pub use aac_decoder::*;\npub use aac_encoder::*;"),
])
audio_patch("runtime/audio_decoder_dispatch.rs", [
    ("aac::{AacDecoder, AacError},", "aac::{AacDecoder, AacError, AacEncodeError},"),
    ("    Aac(#[from] AacError),", "    Aac(#[from] AacError),\n    #[error(\"{0}\")]\n    AacEncode(#[from] AacEncodeError),"),
])
audio_patch("runtime/audio_encoder_dispatch.rs", [
    ("codec::{AudioEncoder, AudioEncoderFactory,", "codec::{aac::AacEncoder, AudioEncoder, AudioEncoderFactory,"),
    ("    // Aac(AacDecoder),", "    Aac(AacEncoder),"),
    ("            Dispatch::Opus(dec) => dec.output_type(),", "            Dispatch::Aac(enc) => enc.output_type(),\n            Dispatch::Opus(dec) => dec.output_type(),"),
    ("            Dispatch::Opus(dec) => dec.input_type(),", "            Dispatch::Aac(enc) => enc.input_type(),\n            Dispatch::Opus(dec) => dec.input_type(),"),
    ("            Dispatch::Opus(dec) => Ok(dec.encode(samples, output)?),", "            Dispatch::Aac(enc) => Ok(enc.encode(samples, output)?),\n            Dispatch::Opus(dec) => Ok(dec.encode(samples, output)?),"),
    ("            // AudioCodec::Mpeg4Aac | AudioCodec::Mpeg4AacEld => Dispatch::Aac?),", "            AudioCodec::Mpeg4Aac | AudioCodec::Mpeg4AacEld => Dispatch::Aac(AacEncoder::new(input, output)?),"),
])
print("BMW TEST 08 AAC-LC and AAC-ELD encoder wired into CatPlay")


# TEST 09B: passive control-channel decoding. AirPlay uses RTP-shaped
# control datagrams as well as (potentially) conventional RTCP reports.
# Do not transmit a guessed sync/report/retransmit response to the vehicle.
control = base / "rtp/rtcp_session.rs"
if 'debug!("Unsupported RTCP payload: {data:?}");' not in control.read_text():
    raise SystemExit("Unexpected RTCP implementation")
control.write_text(r'''
use catplay_tokio::{UdpSession, UdpSocketPeer};
use catplay_util::EventSleeper;
use log::{debug, info, warn};
use crate::rtsp_frame::RtspError;

#[derive(Debug, PartialEq, Eq)]
pub enum BmwControlPacket {
    AirplayTiming { response: bool, origin: u64, receive: u64, transmit: u64 },
    AirplaySync { rtp: u32, ntp: u64, next_rtp: u32 },
    AirplayRetransmit { first: u16, count: u16 },
    AirplayRetransmitReply { bytes: usize },
    RtcpSenderReport { ssrc: u32, ntp: u64, rtp: u32, packets: u32, octets: u32 },
    RtcpReceiverReport { ssrc: u32, reports: u8, first_fraction_lost: Option<u8>,
        first_extended_sequence: Option<u32>, first_jitter: Option<u32> },
    RtcpGenericNack { sender_ssrc:u32, media_ssrc:u32, first_pid:u16, first_blp:u16, entries:usize },
    Unknown { packet_type: u8, bytes: usize },
}

fn u16be(s: &[u8], offset: usize) -> Option<u16> {
    Some(u16::from_be_bytes(s.get(offset..offset+2)?.try_into().ok()?))
}
fn u32be(s: &[u8], offset: usize) -> Option<u32> {
    Some(u32::from_be_bytes(s.get(offset..offset+4)?.try_into().ok()?))
}
fn u64be(s: &[u8], offset: usize) -> Option<u64> {
    Some(u64::from_be_bytes(s.get(offset..offset+8)?.try_into().ok()?))
}

// Recognition only. Unknown or compound packets must not trigger responses.
// AirPlay layouts refer to the public unofficial specification, not a
// verified BMW capture. RTCP SR/RR lengths are checked per RFC 3550.
pub fn bmw_decode_control(data: &[u8]) -> Option<BmwControlPacket> {
    if data.len() < 4 || data[0] >> 6 != 2 { return None; }
    match data[1] {
        0xd2 | 0xd3 if data.len() == 32 && u16be(data, 2)? == 7 =>
            Some(BmwControlPacket::AirplayTiming {
                response: data[1] == 0xd3, origin: u64be(data,8)?,
                receive: u64be(data,16)?, transmit: u64be(data,24)?,
            }),
        0xd4 if data.len() == 20 =>
            Some(BmwControlPacket::AirplaySync {
                rtp: u32be(data,4)?, ntp: u64be(data,8)?, next_rtp: u32be(data,16)?,
            }),
        // Shairport Sync sends an eight-byte AirPlay resend request.
        // Keep the twelve-byte layout already recognized by TEST09B.
        // Recognition is passive: no retransmission or response is generated.
        0xd5 if data.len() == 8 && u16be(data,2)? == 1 && u16be(data,6)? != 0 =>
            Some(BmwControlPacket::AirplayRetransmit {
                first: u16be(data,4)?, count: u16be(data,6)?,
            }),
        0xd5 if data.len() == 12 =>
            Some(BmwControlPacket::AirplayRetransmit {
                first: u16be(data,8)?, count: u16be(data,10)?,
            }),
        // TEST29: observed BMW header 80d50003, length 16. The AirPlay
        // PT=85 family is a resend request, but this layout is NOT verified.
        // Classify as unknown, not a decoded request, and never retransmit.
        0xd5 if data.len() == 16 && data[0] == 0x80 && u16be(data,2)? == 3 =>
            Some(BmwControlPacket::Unknown { packet_type:0xd5, bytes:16 }),
        0xd6 if data.len() >= 16 =>
            Some(BmwControlPacket::AirplayRetransmitReply { bytes: data.len() }),
        200 | 201 => {
            let len = (usize::from(u16be(data,2)?) + 1) * 4;
            if len > data.len() || len < 8 { return None; }
            let reports = data[0] & 31;
            // Do not assume meaning of padded or profile-specific extra fields.
            if data[0] & 32 != 0 { return None; }
            let body = &data[..len];
            if data[1] == 200 {
                if len < 28 + usize::from(reports)*24 { return None; }
                Some(BmwControlPacket::RtcpSenderReport {
                    ssrc: u32be(body,4)?, ntp: u64be(body,8)?,
                    rtp: u32be(body,16)?, packets: u32be(body,20)?, octets: u32be(body,24)?,
                })
            } else {
                if len < 8 + usize::from(reports)*24 { return None; }
                Some(BmwControlPacket::RtcpReceiverReport {
                    ssrc: u32be(body,4)?, reports,
                    first_fraction_lost: if reports>0 {Some(*body.get(12)?)} else {None},
                    first_extended_sequence: if reports>0 {Some(u32be(body,16)?)} else {None},
                    first_jitter: if reports>0 {Some(u32be(body,20)?)} else {None},
                })
            }
        },
        // RFC 4585 Generic NACK (RTPFB PT=205, FMT=1).
        // Accept an unpadded complete packet; do not act on unverified data.
        205 if data[0]&31 == 1 => {
            let len=(usize::from(u16be(data,2)?)+1)*4;
            if data[0]&32!=0 || len!=data.len() || len<16 {return None;}
            Some(BmwControlPacket::RtcpGenericNack {
                sender_ssrc:u32be(data,4)?,media_ssrc:u32be(data,8)?,
                first_pid:u16be(data,12)?,first_blp:u16be(data,14)?,
                entries:(len-12)/4,
            })
        },
        0xd2..=0xd6 => None,
        packet_type => Some(BmwControlPacket::Unknown { packet_type, bytes: data.len() }),
    }
}

/// Only log the common four-byte header of unknown control packets; never
/// export unknown payload bytes, auth material, or audio.
pub fn bmw_control_header_hex(data:&[u8])->String {
    if data.first().is_none_or(|b|b>>6!=2){return "non-v2".into();}
    data.iter().take(4).map(|b|format!("{b:02x}")).collect::<Vec<_>>().join("")
}
#[derive(Default)]
pub struct RtcpSession {
    stream:Option<crate::msg::StreamType>,
    received:u64,malformed:u64,unknown:u64,resend_requests:u64,
    requested_packets:u64,nacks:u64,last_report:Option<std::time::Instant>,
    last_unknown:Option<std::time::Instant>,
}

impl RtcpSession {
    pub fn for_stream(stream:crate::msg::StreamType)->Self {
        Self{stream:Some(stream),..Self::default()}
    }
}
impl UdpSession for RtcpSession {
    type Error = RtspError;
    fn on_datagram(&mut self, data: &mut [u8], peer: std::net::SocketAddr, _sink: &dyn UdpSocketPeer<Self>) -> Result<(), Self::Error> {
        let now=std::time::Instant::now();
        self.received+=1;
        let parsed=bmw_decode_control(data);
        match &parsed {
            Some(BmwControlPacket::AirplayRetransmit { count,.. })=>{
                self.resend_requests+=1;self.requested_packets+=u64::from(*count);
            }
            Some(BmwControlPacket::RtcpGenericNack { .. })=>self.nacks+=1,
            Some(BmwControlPacket::Unknown { .. })=>self.unknown+=1,
            None=>self.malformed+=1,
            _=>{}
        }
        match parsed {
            Some(BmwControlPacket::Unknown { packet_type, bytes }) => {
                if self.last_unknown.is_none_or(|t|now.duration_since(t)>=std::time::Duration::from_secs(2)){
                    if packet_type==0xd5 && bytes==16 && data.starts_with(&[0x80,0xd5,0,3]) {
                        info!("BMW TEST 29: AirPlay resend-family candidate; unverified layout; stream={:?} bytes={bytes} header_hex={} control_tx=0",
                            self.stream.map(|s|s as u8),bmw_control_header_hex(data));
                    } else {
                        info!("BMW TEST 26: unknown audio control {peer} type={packet_type} bytes={bytes} header_hex={}",bmw_control_header_hex(data));
                    }
                    self.last_unknown=Some(now);
                }
            }
            Some(packet) => {
                // For known packet layouts only, log numeric decoded fields.
                if self.received<=4 || self.last_report.is_none_or(|t|now.duration_since(t)>=std::time::Duration::from_secs(5)){
                    info!("BMW TEST 09B audio control from {peer}: {packet:?}");
                }
            }
            None => {
                if self.last_unknown.is_none_or(|t|now.duration_since(t)>=std::time::Duration::from_secs(2)){
                    warn!("BMW TEST 09B malformed audio control from {peer}: stream={:?} bytes={} header_hex={}",self.stream.map(|s|s as u8),data.len(),bmw_control_header_hex(data));
                    self.last_unknown=Some(now);
                }
            }
        }
        if self.last_report.is_none_or(|t|now.duration_since(t)>=std::time::Duration::from_secs(5)){
            info!("BMW TEST 26: RTCP RX stream={:?} peer={peer} received={} malformed={} unknown={} resend_requests={} requested_packets={} nacks={} control_tx=0",
                self.stream.map(|s|s as u8),self.received,self.malformed,self.unknown,self.resend_requests,self.requested_packets,self.nacks);
            self.last_report=Some(now);
        }
        Ok(())
    }
}
impl EventSleeper for RtcpSession {}
''')

patch("carplay_tx/transmitter_impl.rs", [
    ("            player.is_some(),\n            false,\n            true,\n", "            player.is_some(),\n            false,\n            false,\n"),
    ('        info!("Audio setup response received: {resp:?}");',
     '        if resp.stream_type != stream_type || resp.data_port == 0 || resp.control_port == Some(0) {\n            return Err(RtspError::ProtocolViolationGeneric);\n        }\n        info!("BMW TEST 09B audio setup response: {resp:?}");'),
])
patch("rtp/record/rtp_session_tx.rs", [
    ('        debug!("Detected Eof on RTP Tx socket: {error:?}");',
     '        if let Some(sink) = self.recorder_sink.as_mut() { sink.stop(false); }\n        self.recorder.take();\n        debug!("Detected Eof on RTP Tx socket: {error:?}");'),
    ("    fn drop(&mut self) {}", "    fn drop(&mut self) {\n        if let Some(sink) = self.recorder_sink.as_mut() { sink.stop(false); }\n    }"),
])
print("BMW TEST 09B passive audio control decoding and guarded audio setup applied")

patch("carplay_tx/transmitter_proxy.rs", [
    ("        let mut closed = self.closed.subscribe();\n\n        while closed.changed().await.is_ok() {", "        let mut closed = self.closed.subscribe();\n        if let Some(err) = closed.borrow().clone() {\n            return err;\n        }\n\n        while closed.changed().await.is_ok() {"),
])


# TEST25: allow a sender to drop only queued, not-yet-submitted video ops
# when the screen resource is yielded, preserving shutdown and TCP state.
patch("screen/tx/screen_tx_proxy.rs", [
    ("impl ScreenTransmitSink for ScreenTransmitProxy {", """
impl ScreenTransmitProxy {
    pub fn discard_pending_video(&mut self) -> usize {
        let mut ops=self.queue.lock().unwrap();
        let before=ops.len();
        ops.retain(|op|op.is_shutdown());
        let dropped=before-ops.len();
        self.needs_keyframe=true;
        self.last_config=None;
        self.notify_frame_consumed.notify();
        dropped
    }
}
impl ScreenTransmitSink for ScreenTransmitProxy {"""),
])


# TEST26: observational encoder ring statistics only; do not change drain
# behavior, packet size, timestamp progression, cipher, or resampling.
patch("rtp/record/rtp_recorder.rs", [
    ("    last_send: Option<Instant>,", """    last_send: Option<Instant>,
    diag_at: Instant,
    diag_peak_samples: usize,
    diag_overflow_samples: u64,
    diag_consumed_samples: u64,"""),
    ("                last_send: None,", """                last_send: None,
                diag_at: Instant::now(),
                diag_peak_samples: 0,
                diag_overflow_samples: 0,
                diag_consumed_samples: 0,"""),
    ("        let (overflow, readable) = self.ring.readable_slice();", """        let (overflow, readable) = self.ring.readable_slice();
        self.diag_peak_samples=self.diag_peak_samples.max(readable.len());
        self.diag_overflow_samples+=overflow as u64;
        let diag_depth=readable.len();"""),
    ("        self.ts = ts;\n        self.seq = seq;", """        self.diag_consumed_samples+=(samples_to_commit-overflow) as u64;
        if self.diag_at.elapsed()>=std::time::Duration::from_secs(5) {
            log::info!("BMW TEST 26: encoder ring stream={} depth_samples={} peak_samples={} overflow_samples={} consumed_samples={} samples_per_packet={}",
                self.stream_type as u8,diag_depth,self.diag_peak_samples,self.diag_overflow_samples,
                self.diag_consumed_samples,self.samples_per_packet.get());
            self.diag_at=Instant::now();
        }
        self.ts = ts;
        self.seq = seq;"""),
])


# TEST26: parameterless requestUI is valid. The prior pinned CatPlay rejected
# this before reaching the app handler (upstream issue #19 / PR #20).
patch("msg/commands/command.rs", [
    ("CommandType::RequestUI => from_value(&from_nested(&mut map)?).map(Command::RequestUI),",
     """CommandType::RequestUI => match map.remove("params") {
                Some(params) => from_value(&params).map(Command::RequestUI),
                None => Ok(Command::RequestUI(CommandRequestUI { url: None })),
            },"""),
])


# TEST26: both RX and TX constructors must initialize the new diagnostic
# counters, with a stream identity even when both remote ports are equal.
rtp_rx_path=base/"rtp/rtp_receiver.rs"
rtp_rx=rtp_rx_path.read_text()
old="let session_ctrl = RtcpSession {};"
if rtp_rx.count(old)!=2:
    raise SystemExit("TEST26 unexpected RTCP construction")
rtp_rx_path.write_text(rtp_rx.replace(old,"let session_ctrl = RtcpSession::for_stream(d.stream_type);"))

# Record receiver progress against its own timebase. No clock adjustments.
patch("carplay_tx/transmitter_impl.rs", [
    ("    next_feedback: Instant,", """    next_feedback: Instant,
    bmw_feedback_previous: [Option<(u64,u64,Instant)>;2],"""),
    ("            next_feedback: Instant::now(),", """            next_feedback: Instant::now(),
            bmw_feedback_previous: [None;2],"""),
    ('        warn!("Stream feedback: {payload:?}");', """        warn!("Stream feedback: {payload:?}");
        let now=Instant::now();
        for stream in &payload.streams {
            let slot=match stream.stream_type {
                StreamType::AltAudio=>0,StreamType::MainHighAudio=>1,_=>continue,
            };
            let Some(sample)=stream.sample_time else {continue;};
            if let Some((id,last,at))=self.bmw_feedback_previous[slot] {
                if id==stream.stream_connection_id {
                    if let Some(delta)=sample.checked_sub(last) {
                        let elapsed=now.duration_since(at).as_secs_f64();
                        if elapsed>0.0 {
                            info!("BMW TEST 26: receiver clock stream={} sample_delta={} local_elapsed_ms={} observed_samples_per_second={:.2} advertised_sr={:?} timestamp={:?} timestamp_raw_ns={:?}",
                                stream.stream_type as u8,delta,(elapsed*1000.0) as u64,delta as f64/elapsed,stream.sr,stream.timestamp,stream.timestamp_raw_ns);
                        }
                    } else {info!("BMW TEST 26: receiver sampleTime reset stream={}",stream.stream_type as u8);}
                }
            }
            self.bmw_feedback_previous[slot]=Some((stream.stream_connection_id,sample,now));
        }"""),
])
patch("clock/timing_server.rs", [
    ('        debug!("Got timesync request {:?}, responding with {:?}", p, resp);',
     '        log::info!("BMW TEST 26: NTP timing rx_xmit={:?} reply_origin={:?} reply_receive={:?} reply_transmit={:?}",p.t3,resp.t1,resp.t2,resp.t3);'),
])
