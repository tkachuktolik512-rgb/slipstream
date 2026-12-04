//! Offline loopback: actual CatPlay RTSP queue, plist serialization and
//! encrypted transport over 127.0.0.1 TCP. Synthetic responses, not BMW firmware.
//! No production code uses this module.
use bytes::BytesMut;
use catplay_carplay::{
    cipher::AirPlayCipherSaltType,
    msg::{AudioFormat, AudioType, Setup, SetupResponse, StreamDescription,
        StreamDescriptionAudio, StreamDescriptionResponse, StreamDescriptionResponseAudio, StreamType},
    rtsp_frame::{HttpStatus, RtspMethod, RtspQueue, RtspRequest, RtspResponse},
    rtsp_transport::{AirPlayTransportCodec, RtspFrame},
};
use std::{
    io::{Read, Write},
    net::{TcpListener, TcpStream, Ipv4Addr},
    time::Duration,
};

struct End {
    socket: TcpStream,
    codec: AirPlayTransportCodec,
    input: BytesMut,
}
impl End {
    fn new(socket: TcpStream, server: bool) -> Self {
        socket.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
        socket.set_write_timeout(Some(Duration::from_secs(3))).unwrap();
        socket.set_nodelay(true).unwrap();
        let mut codec=AirPlayTransportCodec::new(server);
        // Synthetic key, no BMW or Apple credentials.
        codec.encrypt(AirPlayCipherSaltType::Control,[0x39;32]);
        Self { socket,codec,input:BytesMut::new() }
    }
    fn send(&mut self, frame: RtspFrame) {
        let mut bytes=BytesMut::new();
        self.codec.encode(vec![frame], &mut bytes).unwrap();
        for part in bytes.chunks(31) { self.socket.write_all(part).unwrap(); }
    }
    fn receive(&mut self) -> RtspFrame {
        loop {
            if let Some(mut frames)=self.codec.decode(&mut self.input).unwrap() {
                assert_eq!(frames.len(),1,"one outstanding wire message in this harness");
                return frames.pop().unwrap();
            }
            let mut chunk=[0u8;37];
            let n=self.socket.read(&mut chunk).unwrap();
            assert!(n>0,"unexpected loopback EOF");
            self.input.extend_from_slice(&chunk[..n]);
        }
    }
    fn request(&mut self) -> RtspRequest {
        match self.receive() { RtspFrame::Request(r)=>r, _=>panic!("expected request") }
    }
    fn response(&mut self) -> RtspResponse {
        match self.receive() { RtspFrame::Response(r)=>r, _=>panic!("expected response") }
    }
}

fn endpoints() -> (End,End) {
    let listener=TcpListener::bind((Ipv4Addr::LOCALHOST,0)).unwrap();
    let client=TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let (server,_)=listener.accept().unwrap();
    (End::new(client,false),End::new(server,true))
}

fn setup() -> RtspRequest {
    // Reconstruct TEST 11's logged descriptor (without claiming a raw capture).
    let audio=StreamDescriptionAudio::new(
        0,Duration::from_millis(100),StreamType::MainHighAudio,
        AudioFormat::AAC_LC_44100_STEREO,AudioType::Media,
        None,Some(49573),false,false,false);
    RtspRequest::with_plist(RtspMethod::Setup,"/",Setup::new(&[audio.into()])).unwrap()
}

fn reply(cseq:Option<u32>,stream:StreamType,control:Option<u16>) -> RtspResponse {
    let mut desc=StreamDescriptionResponseAudio::new(stream,0,6000,6001,false,false);
    desc.control_port=control;
    let mut response=RtspResponse::new(cseq,HttpStatus::Ok);
    response.set_plist(SetupResponse::new(&[StreamDescriptionResponse::Audio(desc)])).unwrap();
    response
}

#[test]
fn bmw_test12b_encrypted_setup_record_and_feedback() {
    let (mut client,mut receiver)=endpoints();
    let (queue,mut drain)=RtspQueue::new();
    let runtime=tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();

    // First RECORD. The actual gate in TEST12 is tested separately; this
    // verifies queue/serialization/transport, not video or iAP2 readiness.
    let first=queue.request(RtspRequest::new(RtspMethod::Record,"/"));
    for r in drain.drain() { client.send(RtspFrame::Request(r)); }
    let record=receiver.request();
    assert_eq!(record.method.as_ref(),"RECORD");
    receiver.send(RtspFrame::Response(RtspResponse::new(record.cseq,HttpStatus::Ok)));
    drain.feed(client.response());
    runtime.block_on(first).unwrap().ok().unwrap();

    // Hold SETUP response while a separate feedback request is answered.
    let media=queue.request(setup());
    for r in drain.drain() { client.send(RtspFrame::Request(r)); }
    let req=receiver.request();
    assert_eq!(req.method.as_ref(),"SETUP");
    assert_eq!(req.url.as_ref(),"/");
    assert!(req.payload.starts_with(b"bplist00"));
    let plist:Setup=req.get_plist().unwrap();
    assert_eq!(plist.streams.len(),1);
    let StreamDescription::Audio(ref a)=plist.streams[0] else { panic!("audio descriptor"); };
    assert_eq!(a.stream_type,StreamType::MainHighAudio);
    assert_eq!(a.audio_type,AudioType::Media);
    assert_eq!(a.audio_format,AudioFormat::AAC_LC_44100_STEREO);
    assert_eq!(a.audio_latency_ms,100);
    assert_eq!(a.control_port,Some(49573));
    assert_eq!(a.stream_connection_id,0);
    assert!(!a.input);

    for _ in 0..3 {
        let feedback=queue.request(RtspRequest::new(RtspMethod::Post,"/feedback"));
        for r in drain.drain() { client.send(RtspFrame::Request(r)); }
        let fb=receiver.request();
        assert_eq!(fb.url.as_ref(),"/feedback");
        assert_ne!(fb.cseq,req.cseq);
        receiver.send(RtspFrame::Response(RtspResponse::new(fb.cseq,HttpStatus::Ok)));
        drain.feed(client.response());
        runtime.block_on(feedback).unwrap().ok().unwrap();
        assert_eq!(queue.size(),1,"SETUP remains pending");
    }

    // A synthetic success response. Do not infer BMW MainHighAudio ports.
    receiver.send(RtspFrame::Response(reply(req.cseq,StreamType::MainHighAudio,Some(6001))));
    drain.feed(client.response());
    let response:SetupResponse=runtime.block_on(media).unwrap().ok_payload().unwrap();
    let StreamDescriptionResponse::Audio(ref a)=response.streams[0] else { panic!("audio reply"); };
    assert_eq!(a.stream_type,StreamType::MainHighAudio);
    assert_ne!(a.data_port,0);
    let second=queue.request(RtspRequest::new(RtspMethod::Record,"/"));
    for r in drain.drain() { client.send(RtspFrame::Request(r)); }
    let record2=receiver.request();
    assert_eq!(record2.method.as_ref(),"RECORD");
    assert_ne!(record.cseq,record2.cseq);
    receiver.send(RtspFrame::Response(RtspResponse::new(record2.cseq,HttpStatus::Ok)));
    drain.feed(client.response());
    runtime.block_on(second).unwrap().ok().unwrap();
    assert_eq!(queue.size(),0);
    println!("TEST12B encrypted TCP: two RECORDs, AAC descriptor, 3 feedback replies while SETUP pending");
}

#[test]
fn bmw_test12b_legacy_response_optional_control_port() {
    let (mut client,mut receiver)=endpoints();
    // TEST09C actually returned AltAudio dataPort=6003, connection ID 0
    // without controlPort. Recreate those fields, not a byte-for-byte capture.
    let mut a=StreamDescriptionResponseAudio::new(StreamType::AltAudio,0,6003,6001,false,false);
    a.control_port=None;
    let mut resp=RtspResponse::new(Some(5),HttpStatus::Ok);
    resp.set_plist(SetupResponse::new(&[StreamDescriptionResponse::Audio(a)])).unwrap();
    receiver.send(RtspFrame::Response(resp));
    let decoded:SetupResponse=client.response().ok_payload().unwrap();
    let StreamDescriptionResponse::Audio(ref a)=decoded.streams[0] else { panic!("audio"); };
    assert_eq!(a.stream_type,StreamType::AltAudio);
    assert_eq!(a.data_port,6003);
    assert_eq!(a.control_port,None);
    println!("TEST12B: legacy AltAudio response without controlPort decoded");
}

#[test]
fn bmw_test12b_rejected_setup_and_closed_queue() {
    let (mut client,mut receiver)=endpoints();
    let (queue,mut drain)=RtspQueue::new();
    let runtime=tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    let rejected=queue.request(setup());
    for r in drain.drain() { client.send(RtspFrame::Request(r)); }
    let req=receiver.request();
    receiver.send(RtspFrame::Response(RtspResponse::new(req.cseq,HttpStatus::from_code(500))));
    drain.feed(client.response());
    assert!(runtime.block_on(rejected).unwrap().ok().is_err());
    let pending=queue.request(setup());
    for r in drain.drain() { client.send(RtspFrame::Request(r)); }
    let _=receiver.request();
    drop(receiver);
    let mut b=[0u8;1];
    assert_eq!(client.socket.read(&mut b).unwrap(),0);
    drain.close();
    assert!(runtime.block_on(pending).is_err());
    assert_eq!(queue.size(),0);
}
