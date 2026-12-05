package io.github.cfraz89.slipstream.aa;

import java.io.*;
import java.nio.ByteBuffer;
import java.security.KeyStore;
import java.security.cert.X509Certificate;
import java.util.*;
import java.util.concurrent.*;
import javax.net.ssl.*;

/** Actual JSSE TLS 1.2 engines, not a fake wrap() or plaintext test. */
public class AaTlsRecordsTest {
    static final ByteBuffer EMPTY = ByteBuffer.allocate(0);
    static SSLContext context(String store) throws Exception {
        KeyStore ks=KeyStore.getInstance("PKCS12");
        try (InputStream in=new FileInputStream(store)) { ks.load(in,"testpass".toCharArray()); }
        KeyManagerFactory km=KeyManagerFactory.getInstance(KeyManagerFactory.getDefaultAlgorithm());
        km.init(ks,"testpass".toCharArray());
        SSLContext c=SSLContext.getInstance("TLSv1.2");
        c.init(km.getKeyManagers(),new TrustManager[]{new X509TrustManager(){
            public void checkClientTrusted(X509Certificate[] c,String a){}
            public void checkServerTrusted(X509Certificate[] c,String a){}
            public X509Certificate[] getAcceptedIssuers(){return new X509Certificate[0];}
        }},null);
        return c;
    }
    static void check(boolean yes,String message) { if(!yes) throw new AssertionError(message); }
    static void tasks(SSLEngine e) { Runnable r; while((r=e.getDelegatedTask())!=null) r.run(); }
    static boolean step(SSLEngine e,ByteBuffer in,ByteBuffer out) throws Exception {
        switch(e.getHandshakeStatus()) {
            case NEED_TASK: tasks(e); return true;
            case NEED_WRAP: {
                SSLEngineResult r=e.wrap(EMPTY,out);
                check(r.getStatus()==SSLEngineResult.Status.OK,"handshake wrap "+r);
                return true;
            }
            case NEED_UNWRAP: {
                if(in.position()==0) return false;
                in.flip();
                SSLEngineResult r=e.unwrap(in,ByteBuffer.allocate(65536));
                in.compact();
                check(r.getStatus()==SSLEngineResult.Status.OK || r.getStatus()==SSLEngineResult.Status.BUFFER_UNDERFLOW,"handshake unwrap "+r);
                return r.bytesConsumed()>0;
            }
            default:return false;
        }
    }
    static SSLEngine[] pair(SSLContext c) throws Exception {
        SSLEngine a=c.createSSLEngine("localhost",5277),b=c.createSSLEngine();
        a.setUseClientMode(true);b.setUseClientMode(false);
        a.setEnabledProtocols(new String[]{"TLSv1.2"});b.setEnabledProtocols(new String[]{"TLSv1.2"});
        a.beginHandshake();b.beginHandshake();
        ByteBuffer ab=ByteBuffer.allocate(262144),ba=ByteBuffer.allocate(262144);
        for(int i=0;i<1000;i++){
            boolean p=step(a,ba,ab); p=step(b,ab,ba)||p;
            if(a.getHandshakeStatus()==SSLEngineResult.HandshakeStatus.NOT_HANDSHAKING &&
               b.getHandshakeStatus()==SSLEngineResult.HandshakeStatus.NOT_HANDSHAKING){
                check(ab.position()==0&&ba.position()==0,"handshake trailing bytes"); return new SSLEngine[]{a,b};
            }
            check(p,"handshake stalled");
        }
        throw new AssertionError("handshake exceeded bound");
    }
    static byte[] read(DataInputStream in,AaTlsRecords receiver) throws Exception {
        in.readUnsignedByte();in.readUnsignedByte();int length=in.readUnsignedShort();
        return receiver.readFrame(in.readNBytes(length),length);
    }
    public static void main(String[] args) throws Exception {
        SSLContext c=context(args[0]); SSLEngine[] p=pair(c);
        ByteArrayOutputStream wire=new ByteArrayOutputStream();
        AaTlsRecords sender=new AaTlsRecords(p[0],wire),receiver=new AaTlsRecords(p[1],OutputStream.nullOutputStream());
        ExecutorService pool=Executors.newFixedThreadPool(8);
        List<Future<?>> work=new ArrayList<>();
        for(int i=0;i<2000;i++){
            final int id=i;
            work.add(pool.submit(()->{try{
                sender.writeFrame(id%8,11,ByteBuffer.allocate(4).putInt(id).array(),0,4);
            }catch(IOException e){throw new UncheckedIOException(e);}}));
        }
        for(Future<?> f:work) f.get(15,TimeUnit.SECONDS);
        pool.shutdown();check(pool.awaitTermination(5,TimeUnit.SECONDS),"writers did not terminate");
        byte[] large=new byte[32768];new Random(23).nextBytes(large);
        sender.writeFrame(4,11,large,0,large.length);
        DataInputStream in=new DataInputStream(new ByteArrayInputStream(wire.toByteArray()));
        Set<Integer> ids=new HashSet<>();
        for(int i=0;i<2000;i++) check(ids.add(ByteBuffer.wrap(read(in,receiver)).getInt()),"duplicate record");
        check(ids.size()==2000&&ids.stream().allMatch(n->n>=0&&n<2000),"missing record");
        check(Arrays.equals(large,read(in,receiver)),"multi-record frame truncated");
        check(in.read()==-1,"extra bytes");
        wire.reset();
        sender.writeFrame(4,11,new byte[100],0,100);
        byte[] frame=wire.toByteArray();
        boolean bad=false;
        try { receiver.readFrame(Arrays.copyOfRange(frame,4,frame.length-1),frame.length-5); }
        catch(SSLException e){bad=true;}
        check(bad,"truncated TLS record not rejected");
        bad=false;
        try { receiver.readFrame(Arrays.copyOfRange(frame,4,frame.length),frame.length-4); }
        catch(SSLException e){bad=true;}
        check(bad,"invalidated TLS engine reused");
        SSLEngine[] next=pair(c);
        ByteArrayOutputStream fresh=new ByteArrayOutputStream();
        new AaTlsRecords(next[0],fresh).writeFrame(4,11,new byte[]{7,23},0,2);
        check(Arrays.equals(new byte[]{7,23},read(new DataInputStream(new ByteArrayInputStream(fresh.toByteArray())),
            new AaTlsRecords(next[1],OutputStream.nullOutputStream()))),"fresh TLS session failed");
        // Prove the old ordering failure with actual TLS, not a guessed error.
        SSLEngine[] order=pair(c);
        ByteArrayOutputStream orderWire=new ByteArrayOutputStream();
        AaTlsRecords orderSender=new AaTlsRecords(order[0],orderWire);
        orderSender.writeFrame(4,11,new byte[]{1,1},0,2);
        int firstEnd=orderWire.size();
        orderSender.writeFrame(3,11,new byte[]{2,2},0,2);
        byte[] ordered=orderWire.toByteArray();
        boolean rejected=false;
        try {
            read(new DataInputStream(new ByteArrayInputStream(ordered,firstEnd,ordered.length-firstEnd)),
                new AaTlsRecords(order[1],OutputStream.nullOutputStream()));
        } catch(SSLException e) {
            rejected=true;
            System.out.println("TEST23 JSSE: intentionally reversed TLS record rejected: "+e.getClass().getSimpleName());
        }
        check(rejected,"out-of-order TLS record unexpectedly accepted");
        SSLEngine[] broken=pair(c);
        AaTlsRecords brokenWriter=new AaTlsRecords(broken[0],new OutputStream(){
            @Override public void write(int b) throws IOException {throw new IOException("injected write failure");}
        });
        for(int i=0;i<2;i++){
            boolean failed=false;
            try {brokenWriter.writeFrame(4,11,new byte[]{1,2},0,2);}
            catch(IOException e){failed=true;}
            check(failed,"failed transport reused");
        }
        System.out.println("TEST23 JSSE: 2000 concurrent messages, complete multi-record frame, truncated-record rejection, reversed-record rejection, write failure, fresh TLS session OK");
    }
}
