//! TEST16: real CatPlay transmitter, locally permitted resource transfer,
//! simulated stereo AA PCM -> actual MediaAudio -> AAC RTP -> receiver capture.
//! No actual Android Auto client, iAP2 peer, or BMW firmware is used here.
//! The peer is a deliberately simplified localhost RTSP fixture, not BMW.
//! Compare the existing scheduler against the isolated TEST14 feedback patch.
use std::{
    io::{Read,Write,ErrorKind},
    net::{TcpListener,TcpStream,UdpSocket,Ipv4Addr},
    sync::{Arc,atomic::{AtomicBool,AtomicUsize,Ordering}},
    thread,
    time::{Duration,Instant},
};
use bytes::BytesMut;
use catplay_carplay::{
    audio::{AudioRecorder,AudioSinkBox},
    carplay_tx::{AirPlayTransmitter,AirPlayTransmitterBootstrap,AirPlayTransmitterProxy},
    msg::{AudioFormat,AudioType,Display,InfoMessageResponse,InitialSetupResponse,Setup,
        SetupResponse,StreamDescription,StreamDescriptionResponseAudio,StreamDescriptionResponseScreen,StreamType,TeardownPayload},
    rtsp_frame::{HttpStatus,RtspResponse,RtspResult},
    rtsp_transport::{AirPlayTransportCodec,RtspFrame},
    screen::tx::ScreenTransmitSink,
    video::{AvccConfig,AvccConfigExtended,EncodedVideoFrame,Pts},
};
use catplay_hap::HomekitStorageFile;
use tokio_util::sync::CancellationToken;

#[derive(Default)]
struct Observed {
    stop:AtomicBool,
    records:AtomicUsize,
    screen_bytes:AtomicUsize,
    screen_setups:AtomicUsize,
    audio_setups:AtomicUsize,
    media_setup_ack:AtomicBool,
    alt_setups:AtomicUsize,
    alt_teardowns:AtomicUsize,
    alt_packets:AtomicUsize,
    pending_feedback:AtomicUsize,
    audio_bytes:AtomicUsize,
    audio_packets:AtomicUsize,
    received_aac:std::sync::Mutex<Vec<u8>>,
    mode_commands:AtomicUsize,
    inject_control:AtomicBool,
    media_control_port:AtomicUsize,
    expected_latency:AtomicUsize,
    injected_control:AtomicUsize,
    received_control_reply:AtomicUsize,
    simulated_discard:AtomicUsize,
}

struct Peer {
    address:std::net::SocketAddr,
    observed:Arc<Observed>,
    worker:Option<thread::JoinHandle<()>>,
}
impl Drop for Peer {
    fn drop(&mut self) {
        self.observed.stop.store(true,Ordering::Release);
        if let Some(worker)=self.worker.take() { let _=worker.join(); }
    }
}
fn tcp()->TcpListener {
    let l=TcpListener::bind((Ipv4Addr::LOCALHOST,0)).unwrap();
    l.set_nonblocking(true).unwrap(); l
}
fn udp()->UdpSocket {
    let s=UdpSocket::bind((Ipv4Addr::LOCALHOST,0)).unwrap();
    s.set_nonblocking(true).unwrap(); s
}
fn accept(listener:&TcpListener,socket:&mut Option<TcpStream>) {
    if socket.is_none() {
        match listener.accept() {
            Ok((s,_))=>{s.set_nonblocking(true).unwrap(); *socket=Some(s);}
            Err(e) if e.kind()==ErrorKind::WouldBlock=>{},
            Err(e)=>panic!("accept: {e}"),
        }
    }
}
fn respond(s:&mut TcpStream,codec:&mut AirPlayTransportCodec,resp:RtspResponse) {
    let mut bytes=BytesMut::new();
    codec.encode(vec![RtspFrame::Response(resp)],&mut bytes).unwrap();
    // Loopback responses are small; bounded blocking write avoids partial
    // writes on a nonblocking socket.
    s.set_nonblocking(false).unwrap();
    s.set_write_timeout(Some(Duration::from_secs(1))).unwrap();
    s.write_all(&bytes).unwrap();
    s.set_nonblocking(true).unwrap();
}
fn spawn_peer(reject:bool, reject_record:bool, with_alt:bool)->Peer {
    spawn_peer_variant(reject,reject_record,with_alt,false,false,false,true)
}

/// TEST19B independently varies the remote response and AltAudio lifetime.
/// These are synthetic receiver cases, not captures of BMW firmware.
fn spawn_peer_variant(reject:bool, reject_record:bool, with_alt:bool, keep_alt:bool, silent_setup:bool, silent_feedback:bool, second_record:bool)->Peer {
    let control=tcp(); let screen=tcp(); let events=tcp();
    let data=udp(); let alt_data=udp(); let audio_control=udp(); let timing=udp(); let keepalive=udp();
    let address=control.local_addr().unwrap();
    let observed=Arc::new(Observed::default());
    let stats=observed.clone();
    let worker=thread::spawn(move || {
        let started=Instant::now();
        let mut cs=None; let mut ss=None; let mut es=None;
        let mut codec=AirPlayTransportCodec::new(true);
        let mut input=BytesMut::new();
        let mut pending:Option<(Instant,RtspResponse)>=None;
        let mut buf=[0u8;65536];
        let mut control_due:Option<(Instant,u16)>=None;
        while !stats.stop.load(Ordering::Acquire) && started.elapsed()<Duration::from_secs(65) {
            accept(&control,&mut cs); accept(&screen,&mut ss); accept(&events,&mut es);
            if let Some(s)=ss.as_mut() {
                if let Ok(n)=s.read(&mut buf) {
                    stats.screen_bytes.fetch_add(n,Ordering::AcqRel);
                }
            }
            if let Ok((n,_))=alt_data.recv_from(&mut buf) {
                if n>0 { stats.alt_packets.fetch_add(1,Ordering::AcqRel); }
            }
            if let Some((at,seq))=control_due {
                if Instant::now()>=at {
                    let port=stats.media_control_port.load(Ordering::Acquire) as u16;
                    assert_ne!(port,0);
                    let seq=seq.to_be_bytes();
                    let addr=(Ipv4Addr::LOCALHOST,port);
                    audio_control.send_to(&[0x80,0xd5,0,1,seq[0],seq[1],0,1],addr).unwrap();
                    audio_control.send_to(&[0x81,205,0,3,0,0,0,1,0,0,0,0,seq[0],seq[1],0,0],addr).unwrap();
                    audio_control.send_to(&[0x80,0xd5,0,3,0,0,0,0,0,1,0,2,0,0,0,0],addr).unwrap();
                    stats.injected_control.fetch_add(3,Ordering::AcqRel);
                    control_due=None;
                }
            }
            if stats.inject_control.load(Ordering::Acquire) {
                if audio_control.recv_from(&mut buf).is_ok() {stats.received_control_reply.fetch_add(1,Ordering::AcqRel);}
            }
            if let Ok((n,_))=data.recv_from(&mut buf) {
                // For TEST21, the existing session RECORD and successful SETUP suffice.
                assert!(!reject && !reject_record && !silent_setup && stats.media_setup_ack.load(Ordering::Acquire)
                    && stats.records.load(Ordering::Acquire)==if second_record {2} else {1},"premature RTP");
                let mut packet=buf[..n].to_vec();
                use catplay_carplay::rtp::{AsRtpPacket,RtpCipher};
                let mut cipher=RtpCipher::None;
                let p=cipher.decode(&mut packet).unwrap();
                let h=p.header();
                let index=stats.audio_packets.load(Ordering::Acquire);
                assert_eq!(h.version,2);
                assert_eq!(h.payload_type,StreamType::MainHighAudio as u8);
                assert_eq!(h.sequence_number,index as u16);
                assert_eq!(h.timestamp,index as u32*1024);
                if index==100 && stats.inject_control.load(Ordering::Acquire) {
                    // Simulate receiver-side discard after actual UDP arrival.
                    // Request it 100ms later; the sender must not invent a reply.
                    stats.simulated_discard.fetch_add(1,Ordering::AcqRel);
                    control_due=Some((Instant::now()+Duration::from_millis(100),h.sequence_number));
                }
                if index<86 {
                    crate::bmw_audio_lab::adts(&mut stats.received_aac.lock().unwrap(),p.payload());
                }
                stats.audio_bytes.fetch_add(n,Ordering::AcqRel);
                stats.audio_packets.fetch_add(1,Ordering::AcqRel);
            }
            if let Some(s)=cs.as_mut() {
                match s.read(&mut buf) {
                    Ok(0)=>break,
                    Ok(n)=>input.extend_from_slice(&buf[..n]),
                    Err(e) if e.kind()==ErrorKind::WouldBlock=>{},
                    Err(e)=>panic!("control read: {e}"),
                }
                while let Some(frames)=codec.decode(&mut input).unwrap() {
                    for frame in frames {
                        let RtspFrame::Request(req)=frame else {panic!("expected request")};
                        let mut response=RtspResponse::new(req.cseq,HttpStatus::Ok);
                        match (req.method.as_ref(),req.url.as_ref()) {
                            ("SETUP","/setup")=>{
                                response.set_plist(InitialSetupResponse{
                                    event_port:events.local_addr().unwrap().port(),
                                    keep_alive_port:Some(keepalive.local_addr().unwrap().port()),
                                    timing_port:timing.local_addr().unwrap().port(),
                                    streams:None,enabled_features:vec![],
                                }).unwrap();
                            }
                            ("GET","/info")=>{
                                let info=InfoMessageResponse{
                                    manufacturer:"TEST14 localhost fixture".into(),
                                    model:"Synthetic receiver".into(),
                                    name:"CarPlay".into(),source_version:"280.33.8".into(),
                                    device_id:"02:00:00:00:00:01".into(),
                                    displays:vec![Display{uuid:"test14-display".into(),
                                        width_pixels:32,height_pixels:32,max_fps:Some(30),..Default::default()}],
                                    ..Default::default()
                                };
                                response.set_plist(info).unwrap();
                            }
                            ("SETUP","/")=>{
                                let setup:Setup=req.get_plist().unwrap();
                                assert_eq!(setup.streams.len(),1);
                                match &setup.streams[0] {
                                    StreamDescription::Screen(_)=>{
                                        assert_eq!(stats.screen_setups.fetch_add(1,Ordering::AcqRel),0);
                                        assert_eq!(stats.records.load(Ordering::Acquire),0);
                                        response.set_plist(SetupResponse::new(&[
                                            StreamDescriptionResponseScreen::new(screen.local_addr().unwrap().port()).into()
                                        ])).unwrap();
                                    }
                                    StreamDescription::Audio(a)=>{
                                        if a.stream_type==StreamType::AltAudio {
                                            assert!(with_alt);
                                            assert_eq!(a.spf,None,"AltAudio descriptor changed");
                                            assert_eq!(a.audio_latency_ms,100,"AltAudio latency must not change");
                                            if stats.expected_latency.load(Ordering::Acquire)==1000 {
                                                if let Some(path)=std::env::var_os("BMW_TEST27_ALT_SETUP_FILE"){std::fs::write(path,&req.payload).unwrap();}
                                            }
                                            assert_eq!(stats.records.load(Ordering::Acquire),0);
                                            assert_eq!(stats.alt_setups.fetch_add(1,Ordering::AcqRel),0);
                                            response.set_plist(SetupResponse::new(&[
                                                StreamDescriptionResponseAudio::new(a.stream_type,a.stream_connection_id,
                                                    alt_data.local_addr().unwrap().port(),audio_control.local_addr().unwrap().port(),false,false).into()
                                            ])).unwrap();
                                            respond(s,&mut codec,response);
                                            continue;
                                        }
                                        if with_alt {
                                            assert_eq!(stats.alt_setups.load(Ordering::Acquire),1);
                                            assert_eq!(stats.alt_teardowns.load(Ordering::Acquire),usize::from(!keep_alt),"unexpected AltAudio lifetime before 102 SETUP");
                                        }
                                        assert_eq!(stats.records.load(Ordering::Acquire),1);
                                        assert!(stats.screen_bytes.load(Ordering::Acquire)>128,"no screen transport before audio");
                                        assert_eq!(a.stream_type,StreamType::MainHighAudio);
                                        assert_eq!(a.audio_type,AudioType::Media);
                                        assert_eq!(a.audio_format,AudioFormat::AAC_LC_44100_STEREO);
                                        assert!(a.control_port.is_some_and(|p|p!=0));
                                        stats.media_control_port.store(a.control_port.unwrap() as usize,Ordering::Release);
                                        assert_eq!(a.spf,Some(1024),"encoded SETUP samples per access unit");
                                        let expected=stats.expected_latency.load(Ordering::Acquire);
                                        let expected=if expected==0 {100} else {expected};
                                        assert_eq!(u64::from(a.audio_latency_ms),expected as u64,"wrong test SETUP latency");
                                        assert!(!a.input);
                                        if expected==100 && with_alt && keep_alt && !reject && !silent_setup && !silent_feedback && !reject_record && !second_record {
                                            if let Some(path)=std::env::var_os("BMW_TEST20B_SETUP_FILE") {
                                                std::fs::write(path,&req.payload).unwrap();
                                            }
                                        }
                                        if expected==1000 {
                                            if let Some(path)=std::env::var_os("BMW_TEST27_SETUP_FILE"){std::fs::write(path,&req.payload).unwrap();}
                                        }
                                        assert_eq!(stats.audio_setups.fetch_add(1,Ordering::AcqRel),0);
                                        if silent_setup { continue; } // Deliberately never answer stream 102.
                                        if reject {
                                            response=RtspResponse::new(req.cseq,HttpStatus::from_code(500));
                                        } else {
                                            response.set_plist(SetupResponse::new(&[
                                                StreamDescriptionResponseAudio::new(a.stream_type,a.stream_connection_id,
                                                    data.local_addr().unwrap().port(),audio_control.local_addr().unwrap().port(),false,false).into()
                                            ])).unwrap();
                                        }
                                        pending=Some((Instant::now()+Duration::from_millis(2700),response));
                                        continue;
                                    }
                                    _=>panic!("unsupported stream in fixture"),
                                }
                            }
                            ("RECORD","/")=>{
                                let old=stats.records.fetch_add(1,Ordering::AcqRel);
                                assert!(old < if second_record {2} else {1}, "unexpected RECORD");
                                if old==1 {
                                    assert!(pending.is_none() && !reject && !silent_setup);
                                    if reject_record {response=RtspResponse::new(req.cseq,HttpStatus::from_code(500));}
                                }
                            }
                            ("POST","/feedback")=>{
                                if pending.is_some() || (silent_setup && stats.audio_setups.load(Ordering::Acquire)>0) {
                                    stats.pending_feedback.fetch_add(1,Ordering::AcqRel);
                                    if silent_feedback { continue; }
                                }
                            }
                            ("POST","/command")=>{
                                stats.mode_commands.fetch_add(1,Ordering::AcqRel);
                            }
                            ("TEARDOWN",_)=>{
                                let body:TeardownPayload=req.get_plist().unwrap();
                                if body.streams.iter().any(|st|st.stream_type==StreamType::AltAudio) {
                                    assert!(with_alt);
                                    stats.alt_teardowns.fetch_add(1,Ordering::AcqRel);
                                }
                            },
                            _=>panic!("unexpected {} {}",req.method.as_ref(),req.url.as_ref()),
                        }
                        respond(s,&mut codec,response);
                    }
                }
                if pending.as_ref().is_some_and(|(due,_)|Instant::now()>=*due) {
                    let (_,response)=pending.take().unwrap();
                    respond(s,&mut codec,response);
                    if !reject { stats.media_setup_ack.store(true,Ordering::Release); }
                }
            }
            thread::sleep(Duration::from_millis(5));
        }
    });
    Peer{address,observed,worker:Some(worker)}
}

/// Local AAC test source: starts at CatPlay's normal callback, but remains
/// blocked on the second RECORD acknowledgment, not a local setup success.
struct GatedRecorder {
    sink:Option<Arc<std::sync::Mutex<AudioSinkBox<i16>>>>,
    gate:CancellationToken,
    stop:CancellationToken,
    task:Option<tokio::task::JoinHandle<()>>,
    bridge:Arc<crate::media_audio::MediaAudio>,
}
impl AudioRecorder for GatedRecorder {
    type Sample=i16;
    fn init(&mut self,sink:AudioSinkBox<i16>)->RtspResult<()> {
        self.sink=Some(Arc::new(std::sync::Mutex::new(sink))); Ok(())
    }
    fn start(&mut self) {
        self.stop(false);
        let Some(sink)=self.sink.clone() else { return };
        let gate=self.gate.clone(); let stop=self.stop.clone(); let bridge=self.bridge.clone();
        self.task=Some(tokio::spawn(async move {
            tokio::select! { biased; _=stop.cancelled()=>return, _=gate.cancelled()=>{} }
            // The synthetic 48 kHz source represents PCM already delivered by AA,
            // not a real AA transport. Do not feed stale PCM before RECORD #2.
            assert!(bridge.accept());
            for i in 0..4 { assert!(bridge.push_pcm(&crate::bmw_audio_lab::pcm(i))); }
            let mut index=4;
            let mut tick=tokio::time::interval(Duration::from_millis(10));
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                tokio::select! { biased; _=stop.cancelled()=>return, _=tick.tick()=>{} }
                let mut sink=sink.lock().unwrap();
                assert!(bridge.push_pcm(&crate::bmw_audio_lab::pcm(index)));
                index+=1;
                if sink.writable()>=882 {sink.write(&bridge.tick());}
            }
        }));
    }
    fn stop(&mut self,_drain:bool) { if let Some(t)=self.task.take(){t.abort(); self.bridge.disable();} }
}
impl Drop for GatedRecorder {fn drop(&mut self){self.stop(false);}}

async fn wait_for(label:&str, budget:Duration, mut f:impl FnMut()->bool) {
    tokio::time::timeout(budget,async {
        while !f() {tokio::time::sleep(Duration::from_millis(10)).await;}
    }).await.unwrap_or_else(|_|panic!("loopback timeout: {label} ({budget:?})"));
}

async fn wait_until(f:impl FnMut()->bool) {
    wait_for("event",Duration::from_secs(4),f).await;
}

async fn exercise(reject:bool,reject_record:bool) {
    let mut peer=spawn_peer(reject,reject_record,false);
    let s=&peer.observed;
    let tx=AirPlayTransmitterProxy::connect(AirPlayTransmitterBootstrap{
        homekit:HomekitStorageFile::memory(),peer_ip:peer.address,
        controller_features:vec![],remote_homekit_id:None,
        device_id:"02:00:00:00:00:02".into(),mac_address:"02:00:00:00:00:02".into(),
        pair_verify_first:false,
    }).await.unwrap();
    let mut screen=tx.setup_screen(Duration::from_millis(100)).await.unwrap();
    tx.record().await.unwrap();

    // Real 32x32 black H264 IDR encoded with libx264 (SPS/PPS/IDR only).
    let h264=[
        0,0,0,1,0x67,0x42,0xc0,0x0a,0xdc,0x96,0xc0,0x44,0,0,3,0,4,0,0,3,0,0x0a,0x3c,0x48,0x9e,
        0,0,0,1,0x68,0xce,0x0f,0xc8,
        0,0,0,1,0x65,0x88,0x84,0x3a,0x26,0x28,0,9,2,0xc9,0xd7,0x5e,
    ];
    let au=crate::access_unit::split_access_unit(&h264,crate::airplay::VideoCodec::H264);
    let frame=EncodedVideoFrame{
        pts:Pts(Instant::now()+Duration::from_millis(100)),width:32,height:32,
        data:BytesMut::from(au.data.as_slice()),nal_offsets:Some(au.nals),is_keyframe:Some(true),
        config:Some(AvccConfigExtended{
            hevc:false,avcc:AvccConfig{nal_size_len:4,sps_pps:au.parameter_sets},
            video_latency:Duration::ZERO,width:32,height:32,respect_timestamps:true,view:None,
        }),header_buf:BytesMut::new(),chacha_tag_buf:BytesMut::new(),
    };
    assert!(screen.push_frame(frame).await.is_ok());
    wait_until(||s.screen_bytes.load(Ordering::Acquire)>256).await;
    // Local resource-manager candidate only. Fixture acknowledges the modes;
    // no actual BMW ownership is implied.
    use catplay_carplay::modes::{ResourceController,ResourceManager,ResourceConstraint,EntityEnum};
    let current=ResourceController::new(ResourceManager::controller_owned(),
        ResourceManager::accessory_owned(ResourceConstraint::UserInitiated,ResourceConstraint::Anytime));
    let modes=crate::bmw_resource_lab::candidate(&current,true,true,true,true).expect("fixture permits transfer");
    assert_eq!(current.main_audio.entity(),EntityEnum::Accessory);
    assert_eq!(modes.main_audio.entity(),EntityEnum::Controller);
    tx.assert_modes(modes.serialize_to_state()).await.unwrap();
    assert_eq!(s.mode_commands.load(Ordering::Acquire),1);

    let gate=CancellationToken::new(); let stop=CancellationToken::new();
    let bridge=Arc::new(crate::media_audio::MediaAudio::default());
    bridge.pending();
    let recorder=GatedRecorder{sink:None,gate:gate.clone(),stop:stop.clone(),task:None,bridge:bridge.clone()};
    let setup=tx.setup_audio(Duration::from_millis(100),StreamType::MainHighAudio,
        AudioFormat::AAC_LC_44100_STEREO,AudioType::Media,None,Box::new(recorder)).await;
    let count=s.pending_feedback.load(Ordering::Acquire);
    let expected=std::env::var("BMW14_EXPECT_FEEDBACK").unwrap_or_else(|_|"0".into());
    println!("TEST14 scheduler: pending feedback={count}, expected={expected}, rejected={reject}, screen_bytes={}",
        s.screen_bytes.load(Ordering::Acquire));
    if expected=="1" { assert!(count>=2,"feedback starved during 2700ms SETUP"); }
    else { assert_eq!(count,0,"baseline scheduler unexpectedly concurrent"); }
    assert_eq!(s.records.load(Ordering::Acquire),1);
    assert_eq!(s.audio_bytes.load(Ordering::Acquire),0);
    if reject {
        assert!(setup.is_err());
        stop.cancel();
        println!("TEST14 rejected SETUP: no second RECORD, no RTP");
    } else {
        let audio=setup.unwrap();
        let record=tx.record().await;
        if reject_record {
            assert!(record.is_err());
            stop.cancel();
            tokio::time::sleep(Duration::from_millis(250)).await;
            assert_eq!(s.audio_packets.load(Ordering::Acquire),0);
            println!("TEST16 rejected RECORD2: no RTP received");
        } else {
            record.unwrap();
            gate.cancel();
            wait_until(||s.audio_packets.load(Ordering::Acquire)>=86).await;
            stop.cancel();
            assert_eq!(s.records.load(Ordering::Acquire),2);
            let captured=s.received_aac.lock().unwrap();
            assert!(!captured.is_empty());
            if let Some(path)=std::env::var_os("BMW_TEST16_AAC_FILE") {
                std::fs::write(path,&*captured).unwrap();
            }
            println!("TEST16 receiver captured 86 AAC access units from actual transmitter; {} bytes ADTS",captured.len());
        }
        bridge.disable();
        drop(audio);
    }
    drop(screen);
    assert_eq!(s.audio_setups.load(Ordering::Acquire),1);
    // Stop fixture and propagate any peer-thread assertion before releasing
    // the proxy. Its Drop owns its background task lifetime.
    s.stop.store(true,Ordering::Release);
    peer.worker.take().unwrap().join().unwrap();
    drop(tx);
}

#[tokio::test]
async fn bmw_test16_real_proxy_delayed_setup() {
    tokio::time::timeout(Duration::from_secs(20),exercise(false,false)).await.unwrap();
}

#[tokio::test]
async fn bmw_test16_real_proxy_rejected_setup() {
    tokio::time::timeout(Duration::from_secs(20),exercise(true,false)).await.unwrap();
}

#[tokio::test]
async fn bmw_test16_real_proxy_rejected_record2() {
    tokio::time::timeout(Duration::from_secs(20),exercise(false,true)).await.unwrap();
}

#[tokio::test]
async fn bmw17b_runtime_worker_alt_teardown_then_real_pcm() {
    runtime_worker_case(false,false,false,false,true,false).await;
}

#[tokio::test]
async fn bmw19b_retained_alt_and_real_pcm() {
    runtime_worker_case(true,false,false,false,true,false).await;
}

#[tokio::test]
async fn bmw19b_retained_alt_rejected_setup_no_media() {
    runtime_worker_case(true,true,false,false,true,false).await;
}

#[tokio::test]
async fn bmw19b_retained_alt_unanswered_setup_no_media() {
    runtime_worker_case(true,false,true,false,true,false).await;
}

#[tokio::test]
async fn bmw20_feedback_timeout_does_not_cancel_delayed_setup() {
    runtime_worker_case(true,false,false,true,true,false).await;
}

#[tokio::test]
async fn bmw20_both_unanswered_wait_for_setup_deadline() {
    runtime_worker_case(true,false,true,true,true,false).await;
}

#[tokio::test]
async fn bmw21_one_record_then_media_setup_and_real_rtp() {
    runtime_worker_case(true,false,false,false,false,false).await;
}

#[tokio::test]
async fn bmw21_rejected_setup_never_releases_rtp() {
    runtime_worker_case(true,true,false,false,false,false).await;
}

#[tokio::test]
async fn bmw21_unanswered_setup_never_releases_rtp() {
    runtime_worker_case(true,false,true,true,false,false).await;
}

#[tokio::test]
async fn bmw21_delayed_setup_missing_feedback_one_record() {
    runtime_worker_case(true,false,false,true,false,false).await;
}

#[tokio::test]
async fn bmw22_auto_continuous_beyond_old_deadline(){
    runtime_worker_case(true,false,false,false,false,true).await;
}

#[tokio::test]
async fn bmw26_latency_150ms_bench(){
    runtime_worker_case_latency(true,false,false,false,false,false,150).await;
}
#[tokio::test]
async fn bmw26_latency_200ms_bench(){
    runtime_worker_case_latency(true,false,false,false,false,false,200).await;
}
#[tokio::test]
async fn bmw27_latency_1000_bench(){
    // Same live worker entry point when the release feature is enabled.
    runtime_worker_case_latency(true,false,false,false,false,false,1000).await;
}
async fn runtime_worker_case(keep_alt:bool,reject:bool,silent_setup:bool,silent_feedback:bool,second_record:bool,continuous:bool) {
    runtime_worker_case_latency(keep_alt,reject,silent_setup,silent_feedback,second_record,continuous,100).await;
}
async fn runtime_worker_case_latency(keep_alt:bool,reject:bool,silent_setup:bool,silent_feedback:bool,second_record:bool,continuous:bool,latency:u64) {
    tokio::time::timeout(Duration::from_secs(if continuous {55} else {20}),async {
        use catplay_carplay::modes::{ResourceController,ResourceManager,ResourceConstraint};
        use crate::bmw_media_output::Output;
        let mut peer=spawn_peer_variant(reject,false,true,keep_alt,silent_setup,silent_feedback,second_record);
        let s=&peer.observed;
        s.inject_control.store(continuous,Ordering::Release);
        s.expected_latency.store(latency as usize,Ordering::Release);
        let tx=AirPlayTransmitterProxy::connect(AirPlayTransmitterBootstrap{
            homekit:HomekitStorageFile::memory(),peer_ip:peer.address,
            controller_features:vec![],remote_homekit_id:None,
            device_id:"02:00:00:00:00:02".into(),mac_address:"02:00:00:00:00:02".into(),
            pair_verify_first:false,
        }).await.unwrap();
        let mut screen=tx.setup_screen(Duration::from_millis(100)).await.unwrap();
        let alt_gate=CancellationToken::new();
        let alt_stop=CancellationToken::new();
        let alt=tx.setup_audio(Duration::from_millis(100),StreamType::AltAudio,
            AudioFormat::AAC_ELD_44100_STEREO,AudioType::Default,None,
            Box::new(crate::airplay::BmwTestSilence::new(882,alt_gate.clone(),alt_stop.clone()))).await.unwrap();
        tx.record().await.unwrap();
        let h264=[
            0,0,0,1,0x67,0x42,0xc0,0x0a,0xdc,0x96,0xc0,0x44,0,0,3,0,4,0,0,3,0,0x0a,0x3c,0x48,0x9e,
            0,0,0,1,0x68,0xce,0x0f,0xc8,
            0,0,0,1,0x65,0x88,0x84,0x3a,0x26,0x28,0,9,2,0xc9,0xd7,0x5e,
        ];
        let au=crate::access_unit::split_access_unit(&h264,crate::airplay::VideoCodec::H264);
        assert!(screen.push_frame(EncodedVideoFrame{
            pts:Pts(Instant::now()+Duration::from_millis(100)),width:32,height:32,
            data:BytesMut::from(au.data.as_slice()),nal_offsets:Some(au.nals),is_keyframe:Some(true),
            config:Some(AvccConfigExtended{hevc:false,avcc:AvccConfig{nal_size_len:4,sps_pps:au.parameter_sets},
                video_latency:Duration::ZERO,width:32,height:32,respect_timestamps:true,view:None}),
            header_buf:BytesMut::new(),chacha_tag_buf:BytesMut::new(),
        }).await.is_ok());
        wait_for("TEST17B screen transport",Duration::from_secs(4),||s.screen_bytes.load(Ordering::Acquire)>256).await;
        // The real live AltAudio silence source, rather than a permanently gated dummy.
        alt_gate.cancel();
        wait_for("TEST19C active AltAudio RTP",Duration::from_secs(4),||s.alt_packets.load(Ordering::Acquire)>0).await;
        let alt_before_media=s.alt_packets.load(Ordering::Acquire);
        let current=ResourceController::new(ResourceManager::controller_owned(),
            ResourceManager::accessory_owned(ResourceConstraint::UserInitiated,ResourceConstraint::Anytime));
        let next=crate::bmw_resource_lab::candidate(&current,true,true,true,true).unwrap();
        tx.assert_modes(next.serialize_to_state()).await.unwrap();
        let mut alt=Some(alt);
        if !keep_alt {
            alt_stop.cancel();drop(alt.take());tx.drain_teardown_queue().await.unwrap();
        }
        let output=Arc::new(Output::default());
        let source=output.clone();
        let feed=tokio::spawn(async move {
            let mut tick=tokio::time::interval(Duration::from_millis(10));
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            let mut i=0;
            loop {
                tokio::select!{biased;_=source.stop.cancelled()=>break,_=tick.tick()=>{}}
                // Synthetic input, not actual Android Auto; freshness ticks here
                // stand in for the live video loop.
                source.video_ready();
                source.observe_pcm(&crate::bmw_audio_lab::pcm(i));
                i+=1;
            }
        });
        wait_for("TEST17B fresh synthetic PCM and video",Duration::from_secs(4),||output.fresh()).await;
        if continuous {
            assert!(output.take_auto_request());
            assert!(!output.take_auto_request());
        } else {
            assert!(output.request());assert!(output.take_request());
        }
        output.granted.cancel();
        // Exercise the TEST18 observation path before the existing laboratory-only
        // output regression. The diagnostic must neither open 102 nor release PCM.
        if !keep_alt {
            crate::bmw_media_output::observe_after_teardown(
                tx.clone(),output.clone(),Duration::from_secs(1),
            ).await.unwrap();
        }
        assert_eq!(s.alt_teardowns.load(Ordering::Acquire),usize::from(!keep_alt));
        assert_eq!(s.audio_setups.load(Ordering::Acquire),0);
        assert_eq!(s.audio_packets.load(Ordering::Acquire),0);
        assert_eq!(s.records.load(Ordering::Acquire),1);
        assert!(!output.started.load(Ordering::Acquire));
        let trial_started=Instant::now();
        let mut worker=if second_record {
            tokio::spawn(crate::bmw_media_output::run_sequence(tx.clone(),output.clone(),true))
        } else if latency!=crate::bmw_media_output::MAIN_HIGH_AUDIO_LATENCY_MS {
            tokio::spawn(crate::bmw_media_output::run_latency_bench(tx.clone(),output.clone(),latency))
        } else {
            // Call the exact entry point used by the live Android session.
            tokio::spawn(crate::bmw_media_output::run(tx.clone(),output.clone()))
        };
        if reject || silent_setup {
            let result=tokio::time::timeout(Duration::from_secs(10),&mut worker).await
                .expect("worker failed to terminate on SETUP failure").unwrap();
            assert!(result.is_err());
            if silent_feedback {
                assert!(trial_started.elapsed()>=Duration::from_millis(4800),
                    "SETUP terminated early: {:?}",trial_started.elapsed());
                assert_eq!(s.pending_feedback.load(Ordering::Acquire),1,"feedback retried after timeout");
                println!("TEST20 both unanswered: independent SETUP deadline elapsed={:?}",trial_started.elapsed());
            }
            assert!(output.stop.is_cancelled());
            feed.await.unwrap();
            assert_eq!(s.audio_setups.load(Ordering::Acquire),1);
            assert_eq!(s.records.load(Ordering::Acquire),1);
            assert_eq!(s.audio_packets.load(Ordering::Acquire),0);
            assert_eq!(s.alt_teardowns.load(Ordering::Acquire),0);
            assert!(s.alt_packets.load(Ordering::Acquire)>alt_before_media,"AltAudio did not remain active during failed SETUP");
            assert!(!output.started.load(Ordering::Acquire));
            assert_eq!(output.bridge.status(),crate::media_audio::UNAVAILABLE);
            println!("TEST19B failed SETUP: one request, no second RECORD, no RTP, AltAudio retained; silent={silent_setup}");
            s.stop.store(true,Ordering::Release);
            peer.worker.take().unwrap().join().unwrap();
            alt_stop.cancel();drop(alt.take());drop(screen);drop(tx);
            return;
        }
        // The fixture deliberately delays SETUP by 2.7 s; 86 AAC frames
        // require another ~2 s at 44.1 kHz. Do not charge negotiation
        // against the RTP capture deadline. Keep production timeouts intact.
        tokio::select! {
            result=&mut worker=>panic!("media worker exited before PCM gate: {result:?}"),
            _=wait_for("media SETUP and PCM gate",Duration::from_secs(10),
                ||output.started.load(Ordering::Acquire))=>{},
        }
        println!("media gate open; second_record={second_record}; capturing 86 AAC access units");
        tokio::select! {
            result=&mut worker=>panic!("TEST17B worker exited before RTP capture: {result:?}"),
            _=wait_for("TEST17B 86 AAC RTP packets after gate",Duration::from_secs(4),
                ||s.audio_packets.load(Ordering::Acquire)>=86)=>{},
        }
        if continuous {
            let packets=s.audio_packets.load(Ordering::Acquire);
            let video_before=s.screen_bytes.load(Ordering::Acquire);
            screen.discard_pending_video();
            let au=crate::access_unit::split_access_unit(&h264,crate::airplay::VideoCodec::H264);
            assert!(screen.push_frame(EncodedVideoFrame{
                pts:Pts(Instant::now()+Duration::from_millis(100)),width:32,height:32,
                data:BytesMut::from(au.data.as_slice()),nal_offsets:Some(au.nals),is_keyframe:Some(true),
                config:Some(AvccConfigExtended{hevc:false,avcc:AvccConfig{nal_size_len:4,sps_pps:au.parameter_sets},
                    video_latency:Duration::ZERO,width:32,height:32,respect_timestamps:true,view:None}),
                header_buf:BytesMut::new(),chacha_tag_buf:BytesMut::new(),
            }).await.is_ok());
            wait_for("TEST25 screen resume existing socket",Duration::from_secs(3),||s.screen_bytes.load(Ordering::Acquire)>video_before+128).await;
            assert_eq!(s.screen_setups.load(Ordering::Acquire),1);
            assert_eq!(s.records.load(Ordering::Acquire),1);
            println!("TEST25 screen resumed with config and IDR; single screen SETUP and RECORD");
            // Real elapsed time, not mocked clock. The previous 30 s timer
            // would terminate the worker before this interval completed.
            tokio::select! {
                result=&mut worker=>panic!("TEST22 worker stopped before extended observation: {result:?}"),
                _=tokio::time::sleep(Duration::from_secs(32))=>{},
            }
            assert!(!output.stop.is_cancelled());
            assert!(output.healthy());
            assert!(s.audio_packets.load(Ordering::Acquire)>packets+1000,"continuous RTP stalled");
            assert_eq!(s.injected_control.load(Ordering::Acquire),3);
            assert_eq!(s.simulated_discard.load(Ordering::Acquire),1);
            assert_eq!(s.received_control_reply.load(Ordering::Acquire),0,"unexpected control reply");
            println!("TEST26 UDP control: synthetic delayed loss request, 3 injected controls, no speculative TX, continuous RTP");
            // Exercise the same live media worker and bridge across resource
            // suspension. This is a local sender test, not a BMW speech test.
            let before_mute=s.audio_packets.load(Ordering::Acquire);
            output.bridge.set_resource_muted(true);
            tokio::time::sleep(Duration::from_secs(2)).await;
            assert!(s.audio_packets.load(Ordering::Acquire)>before_mute+40);
            assert!(!output.stop.is_cancelled());
            output.bridge.set_resource_muted(false);
            let before_resume=s.audio_packets.load(Ordering::Acquire);
            tokio::time::sleep(Duration::from_secs(2)).await;
            assert!(s.audio_packets.load(Ordering::Acquire)>before_resume+40);
            assert_eq!(s.audio_setups.load(Ordering::Acquire),1);
            assert_eq!(s.records.load(Ordering::Acquire),1);
            assert_eq!(s.audio_setups.load(Ordering::Acquire),1);
            assert_eq!(s.records.load(Ordering::Acquire),1);
            println!("TEST22 continuous: survived old 30-second limit; received {} RTP packets",s.audio_packets.load(Ordering::Acquire));
        }
        output.stop.cancel();
        worker.await.unwrap().unwrap();feed.await.unwrap();
        assert_eq!(s.alt_setups.load(Ordering::Acquire),1);
        assert_eq!(s.alt_teardowns.load(Ordering::Acquire),usize::from(!keep_alt));
        if keep_alt { assert!(s.alt_packets.load(Ordering::Acquire)>alt_before_media,"no concurrent AltAudio RTP"); }
        assert_eq!(s.audio_setups.load(Ordering::Acquire),1);
        if silent_feedback {
            assert_eq!(s.pending_feedback.load(Ordering::Acquire),1);
            println!("TEST20 missing feedback did not cancel delayed SETUP; actual RTP received");
        } else {
            assert!(s.pending_feedback.load(Ordering::Acquire)>=2);
        }
        assert_eq!(s.records.load(Ordering::Acquire),if second_record {2} else {1});
        let captured=s.received_aac.lock().unwrap();
        if latency==1000 {
            if let Some(path)=std::env::var_os("BMW_TEST27_AAC_FILE"){std::fs::write(path,&*captured).unwrap();}
        }
        if latency==100 && !second_record && !silent_feedback && !continuous {
            if let Some(path)=std::env::var_os("BMW_TEST21_AAC_FILE"){
                std::fs::write(path,&*captured).unwrap();
            }
        }
        if !keep_alt {
            if let Some(path)=std::env::var_os("BMW_TEST17B_AAC_FILE"){
                std::fs::write(path,&*captured).unwrap();
            }
        }
        println!("actual output worker: latency_ms={latency}, keep_alt={keep_alt}, second_record={second_record}, 86 AAC units");
        drop(captured);drop(screen);
        s.stop.store(true,Ordering::Release);
        peer.worker.take().unwrap().join().unwrap();
        alt_stop.cancel();drop(alt.take());
        drop(tx);
    }).await.unwrap();
}
