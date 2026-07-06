package mitm

type CaptureFrame struct {
	Version      uint16              `json:"version"`
	SessionID    string              `json:"session_id"`
	Sequence     uint64              `json:"sequence"`
	TimestampUTC string              `json:"timestamp_utc"`
	Source       string              `json:"source"`
	Payload      CaptureFramePayload `json:"payload"`
}

type CaptureFramePayload struct {
	Kind string `json:"kind"`

	FlowID string `json:"flow_id,omitempty"`
	Side   string `json:"side,omitempty"`

	Method      string              `json:"method,omitempty"`
	URL         string              `json:"url,omitempty"`
	HTTPVersion string              `json:"http_version,omitempty"`
	Headers     map[string][]string `json:"headers,omitempty"`

	StatusCode int    `json:"status_code,omitempty"`
	Reason     string `json:"reason,omitempty"`

	ChunkIndex  uint64 `json:"chunk_index,omitempty"`
	Offset      uint64 `json:"offset,omitempty"`
	BytesBase64 string `json:"bytes_base64,omitempty"`
	SizeBytes   uint64 `json:"size_bytes,omitempty"`
	IsLast      bool   `json:"is_last,omitempty"`

	Error string `json:"error,omitempty"`
}
