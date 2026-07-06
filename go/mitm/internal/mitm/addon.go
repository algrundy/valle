package mitm

import (
	"encoding/base64"
	"log"
	"net/http"
	"strings"
	"sync"

	"github.com/lqqyt2423/go-mitmproxy/proxy"
)

const (
	captureHeader     = "X-Gumbot-Capture"
	sessionHeader     = "X-Gumbot-Session-Id"
	flowHeader        = "X-Gumbot-Flow-Id"
	stepHeader        = "X-Gumbot-Step-Id"
	captureKindHeader = "X-Gumbot-Capture-Kind"
)

type Addon struct {
	proxy.BaseAddon

	emitter        *Emitter
	blocklist      *Blocklist
	captureDefault bool

	mu        sync.Mutex
	flowState map[string]*flowState
}

type flowState struct {
	capture            bool
	requestChunkIndex  uint64
	responseChunkIndex uint64
}

func NewAddon(emitter *Emitter, blocklist *Blocklist, captureDefault bool) *Addon {
	return &Addon{
		emitter:        emitter,
		blocklist:      blocklist,
		captureDefault: captureDefault,
		flowState:      make(map[string]*flowState),
	}
}

func (a *Addon) StartSession() {
	if err := a.emitter.Emit("session_start", nil); err != nil {
		log.Printf("emit session_start failed: %v", err)
	}
}

func (a *Addon) Requestheaders(f *proxy.Flow) {
	if f == nil || f.Request == nil {
		return
	}

	// go-mitmproxy also calls Requestheaders for CONNECT tunnel setup.
	// That is transport plumbing, not an application HTTP flow for capture-core.
	if strings.EqualFold(f.Request.Method, http.MethodConnect) {
		return
	}

	flowID := f.Id.String()
	host := requestHost(f)
	capture := a.shouldCapture(f.Request.Header)
	state := a.ensureFlowState(flowID)
	state.capture = capture

	if a.blocklist.Blocked(host) {
		f.Response = &proxy.Response{
			StatusCode: http.StatusNoContent,
			Header: http.Header{
				"X-Gumshoe-Blocked": []string{"tracker"},
			},
			Body: []byte{},
		}

		if capture {
			a.emitFlowStart(flowID)
			a.emitRequestHeaders(flowID, f)
			a.emitRequestEnd(flowID)
			a.emitResponseHeaders(flowID, "HTTP/1.1", http.StatusNoContent, "No Content", f.Response.Header)
			a.emitResponseEnd(flowID)
			a.emitFlowEnd(flowID)
		} else {
			a.dropFlowState(flowID)
		}
		return
	}

	if !capture {
		return
	}

	a.emitFlowStart(flowID)
	a.emitRequestHeaders(flowID, f)
}

func (a *Addon) Request(f *proxy.Flow) {
	if f == nil || f.Request == nil {
		return
	}

	flowID := f.Id.String()
	state := a.ensureFlowState(flowID)
	if !state.capture {
		return
	}

	if len(f.Request.Body) > 0 {
		index := state.nextRequestChunkIndex()
		a.emitBodyChunk("request_body_chunk", flowID, "request", index, f.Request.Body, true)
	}

	a.emitRequestEnd(flowID)
}

func (a *Addon) Responseheaders(f *proxy.Flow) {
	if f == nil || f.Response == nil {
		return
	}

	flowID := f.Id.String()
	state := a.ensureFlowState(flowID)
	if !state.capture {
		return
	}

	a.emitResponseHeaders(flowID, "HTTP/1.1", f.Response.StatusCode, http.StatusText(f.Response.StatusCode), f.Response.Header)
}

func (a *Addon) Response(f *proxy.Flow) {
	// if f == nil || f.Response == nil {
	// 	return
	// }

	flowID := f.Id.String()
	state := a.ensureFlowState(flowID)
	if !state.capture {
		a.dropFlowState(flowID)
		return
	}

	if len(f.Response.Body) > 0 {
		index := state.nextResponseChunkIndex()
		a.emitBodyChunk("response_body_chunk", flowID, "response", index, f.Response.Body, true)
	}

	a.emitResponseEnd(flowID)
	a.emitFlowEnd(flowID)
}

func (a *Addon) shouldCapture(headers http.Header) bool {
	value := strings.TrimSpace(strings.ToLower(headers.Get(captureHeader)))
	if value == "" {
		return a.captureDefault
	}

	switch value {
	case "1", "true", "yes", "y", "capture":
		return true
	case "0", "false", "no", "n", "drop", "ignore":
		return false
	default:
		return a.captureDefault
	}
}

func (a *Addon) emitFlowStart(flowID string) {
	if err := a.emitter.Emit("flow_start", func(p *CaptureFramePayload) {
		p.FlowID = flowID
	}); err != nil {
		log.Printf("emit flow_start failed: %v", err)
	}
}

func (a *Addon) emitRequestHeaders(flowID string, f *proxy.Flow) {
	if err := a.emitter.Emit("request_headers", func(p *CaptureFramePayload) {
		p.FlowID = flowID
		p.Method = f.Request.Method
		p.URL = f.Request.URL.String()
		p.HTTPVersion = f.Request.Proto
		p.Headers = cloneHeader(f.Request.Header)
	}); err != nil {
		log.Printf("emit request_headers failed: %v", err)
	}
}

func (a *Addon) emitRequestEnd(flowID string) {
	if err := a.emitter.Emit("request_end", func(p *CaptureFramePayload) {
		p.FlowID = flowID
		p.Side = "request"
	}); err != nil {
		log.Printf("emit request_end failed: %v", err)
	}
}

func (a *Addon) emitResponseHeaders(flowID string, version string, statusCode int, reason string, headers http.Header) {
	if strings.TrimSpace(reason) == "" {
		reason = http.StatusText(statusCode)
	}

	if err := a.emitter.Emit("response_headers", func(p *CaptureFramePayload) {
		p.FlowID = flowID
		p.HTTPVersion = version
		p.StatusCode = statusCode
		p.Reason = reason
		p.Headers = cloneHeader(headers)
	}); err != nil {
		log.Printf("emit response_headers failed: %v", err)
	}
}

func (a *Addon) emitResponseEnd(flowID string) {
	if err := a.emitter.Emit("response_end", func(p *CaptureFramePayload) {
		p.FlowID = flowID
		p.Side = "response"
	}); err != nil {
		log.Printf("emit response_end failed: %v", err)
	}
}

func (a *Addon) emitFlowEnd(flowID string) {
	if err := a.emitter.Emit("flow_end", func(p *CaptureFramePayload) {
		p.FlowID = flowID
	}); err != nil {
		log.Printf("emit flow_end failed: %v", err)
	}

	a.dropFlowState(flowID)
}

func (a *Addon) emitBodyChunk(kind string, flowID string, side string, index uint64, body []byte, isLast bool) {
	encoded := base64.StdEncoding.EncodeToString(body)
	if err := a.emitter.Emit(kind, func(p *CaptureFramePayload) {
		p.FlowID = flowID
		p.Side = side
		p.ChunkIndex = index
		p.Offset = 0
		p.BytesBase64 = encoded
		p.SizeBytes = uint64(len(body))
		p.IsLast = isLast
	}); err != nil {
		log.Printf("emit %s failed: %v", kind, err)
	}
}

func (a *Addon) ensureFlowState(flowID string) *flowState {
	a.mu.Lock()
	defer a.mu.Unlock()

	state := a.flowState[flowID]
	if state == nil {
		state = &flowState{capture: a.captureDefault}
		a.flowState[flowID] = state
	}

	return state
}

func (a *Addon) dropFlowState(flowID string) {
	a.mu.Lock()
	delete(a.flowState, flowID)
	a.mu.Unlock()
}

func (s *flowState) nextRequestChunkIndex() uint64 {
	index := s.requestChunkIndex
	s.requestChunkIndex++
	return index
}

func (s *flowState) nextResponseChunkIndex() uint64 {
	index := s.responseChunkIndex
	s.responseChunkIndex++
	return index
}

func requestHost(f *proxy.Flow) string {
	if f != nil && f.Request != nil && f.Request.URL != nil {
		if host := f.Request.URL.Hostname(); host != "" {
			return host
		}
	}
	if f != nil && f.Request != nil && f.Request.Raw() != nil {
		return f.Request.Raw().Host
	}
	return ""
}

func cloneHeader(headers http.Header) map[string][]string {
	out := make(map[string][]string, len(headers))
	for key, values := range headers {
		out[key] = append([]string(nil), values...)
	}
	return out
}
