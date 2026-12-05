package io.github.cfraz89.slipstream.aa;

import java.io.ByteArrayOutputStream;
import java.io.IOException;
import java.io.OutputStream;
import java.nio.ByteBuffer;
import javax.net.ssl.SSLEngine;
import javax.net.ssl.SSLEngineResult;
import javax.net.ssl.SSLException;

/** Ordered application TLS records inside the existing AAP frame format.
 * One writer owns wrap AND transport submission; the reader never holds
 * the writer lock while waiting for socket input. A fatal record or write
 * error permanently poisons this instance. Never reuse it on a new socket.
 */
public final class AaTlsRecords {
    private static final int MAX_WIRE = 65535;
    private static final int MAX_PLAIN = 131080;
    private final SSLEngine engine;
    private final OutputStream output;
    private final Object writer = new Object();
    private final ByteBuffer net;
    private final ByteBuffer app;
    private volatile boolean failed;
    public AaTlsRecords(SSLEngine engine, OutputStream output) {
        this.engine = engine;
        this.output = output;
        net = ByteBuffer.allocate(Math.max(MAX_WIRE, engine.getSession().getPacketBufferSize()));
        app = ByteBuffer.allocate(Math.max(MAX_PLAIN, engine.getSession().getApplicationBufferSize()));
    }
    public void invalidate() { failed = true; }
    private void checkLive() throws SSLException {
        if (failed) throw new SSLException("TLS transport already invalidated");
    }
    private void checkState(SSLEngineResult result) throws SSLException {
        if (result.getStatus() != SSLEngineResult.Status.OK)
            throw new SSLException("AAP TLS record status " + result.getStatus());
        if (result.getHandshakeStatus() == SSLEngineResult.HandshakeStatus.NEED_TASK) {
            Runnable task;
            while ((task = engine.getDelegatedTask()) != null) task.run();
        }
        SSLEngineResult.HandshakeStatus state = engine.getHandshakeStatus();
        if (state != SSLEngineResult.HandshakeStatus.NOT_HANDSHAKING &&
            state != SSLEngineResult.HandshakeStatus.FINISHED)
            throw new SSLException("Unsupported post-auth TLS transition " + state);
    }
    public void writeFrame(int channel, int flags, byte[] bytes, int offset, int length) throws IOException {
        synchronized (writer) {
            try {
                checkLive();
                if (offset < 0 || length < 2 || offset > bytes.length - length || length > MAX_WIRE)
                    throw new SSLException("Invalid outgoing AAP body length");
                ByteArrayOutputStream payload = new ByteArrayOutputStream(length + 64);
                synchronized (engine) {
                    checkLive();
                    ByteBuffer source = ByteBuffer.wrap(bytes, offset, length);
                    while (source.hasRemaining()) {
                        net.clear();
                        SSLEngineResult result = engine.wrap(source, net);
                        checkState(result);
                        if (result.bytesConsumed() == 0 && result.bytesProduced() == 0)
                            throw new SSLException("TLS wrap made no progress");
                        if (payload.size() + net.position() > MAX_WIRE)
                            throw new SSLException("Encrypted AAP frame exceeds wire length");
                        net.flip();
                        byte[] chunk = new byte[net.remaining()];
                        net.get(chunk);
                        payload.write(chunk, 0, chunk.length);
                    }
                }
                checkLive();
                byte[] encrypted = payload.toByteArray();
                if (encrypted.length == 0) throw new SSLException("Empty encrypted frame");
                byte[] frame = new byte[4 + encrypted.length];
                frame[0] = (byte) channel;
                frame[1] = (byte) flags;
                frame[2] = (byte)(encrypted.length >>> 8);
                frame[3] = (byte)encrypted.length;
                System.arraycopy(encrypted, 0, frame, 4, encrypted.length);
                // Keep writer held until all bytes of this frame are submitted.
                output.write(frame);
                output.flush();
            } catch (IOException | RuntimeException e) {
                failed = true;
                throw e;
            }
        }
    }
    public byte[] readFrame(byte[] bytes, int length) throws IOException {
        synchronized (engine) {
            try {
                checkLive();
                if (length <= 0 || length > MAX_WIRE || length > bytes.length)
                    throw new SSLException("Invalid inbound AAP TLS length");
                ByteBuffer source = ByteBuffer.wrap(bytes, 0, length);
                app.clear();
                while (source.hasRemaining()) {
                    SSLEngineResult result = engine.unwrap(source, app);
                    // An AAP encrypted frame must carry complete TLS record(s).
                    // Never drop a partial record and continue using its cipher state.
                    checkState(result);
                    if (result.bytesConsumed() == 0 && result.bytesProduced() == 0)
                        throw new SSLException("TLS unwrap made no progress");
                }
                app.flip();
                byte[] plain = new byte[app.remaining()];
                app.get(plain);
                return plain;
            } catch (IOException | RuntimeException e) {
                failed = true;
                throw e;
            }
        }
    }
}
