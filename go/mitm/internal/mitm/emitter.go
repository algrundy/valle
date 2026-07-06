package mitm

import (
	"encoding/binary"
	"encoding/json"
	"fmt"
	"net"
	"sync"
	"sync/atomic"
	"time"
)

type Emitter struct {
	addr      string
	source    string
	sessionID string
	sequence  atomic.Uint64

	mu   sync.Mutex
	conn net.Conn
}

func NewEmitter(addr string, source string) *Emitter {
	return &Emitter{
		addr:      addr,
		source:    source,
		sessionID: "mitm-" + time.Now().UTC().Format("20060102T150405.000000000Z"),
	}
}

func (e *Emitter) SessionID() string {
	return e.sessionID
}

func (e *Emitter) Emit(kind string, mutate func(*CaptureFramePayload)) error {
	payload := CaptureFramePayload{Kind: kind}
	if mutate != nil {
		mutate(&payload)
	}

	f := CaptureFrame{
		Version:      1,
		SessionID:    e.sessionID,
		Sequence:     e.sequence.Add(1),
		TimestampUTC: time.Now().UTC().Format(time.RFC3339Nano),
		Source:       e.source,
		Payload:      payload,
	}

	return e.Write(f)
}

func (e *Emitter) Write(f CaptureFrame) error {
	buf, err := json.Marshal(f)
	if err != nil {
		return fmt.Errorf("marshal capture frame: %w", err)
	}

	if len(buf) > 16*1024*1024 {
		return fmt.Errorf("capture frame too large: %d", len(buf))
	}

	var lenbuf [4]byte
	binary.BigEndian.PutUint32(lenbuf[:], uint32(len(buf)))

	e.mu.Lock()
	defer e.mu.Unlock()

	if err := e.ensureConnLocked(); err != nil {
		return err
	}

	if _, err := e.conn.Write(lenbuf[:]); err != nil {
		e.dropConnLocked()
		return err
	}
	if _, err := e.conn.Write(buf); err != nil {
		e.dropConnLocked()
		return err
	}

	return nil
}

func (e *Emitter) ensureConnLocked() error {
	if e.conn != nil {
		return nil
	}

	conn, err := net.Dial("tcp", e.addr)
	if err != nil {
		return fmt.Errorf("connect capture-core %s: %w", e.addr, err)
	}

	e.conn = conn
	return nil
}

func (e *Emitter) dropConnLocked() {
	if e.conn != nil {
		_ = e.conn.Close()
		e.conn = nil
	}
}
