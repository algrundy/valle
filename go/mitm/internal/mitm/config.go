package mitm

import "os"

type Config struct {
	ProxyAddr         string
	CaptureCoreAddr   string
	BlocklistPath     string
	CertPath          string
	StreamLargeBodies int64
	SSLInsecure       bool
	Source            string
	CaptureDefault    bool
}

func LoadConfig() Config {
	return Config{
		ProxyAddr:         envOr("MITM_ADDR", ":9080"),
		CaptureCoreAddr:   envOr("CAPTURE_CORE_ADDR", "capture-core:7879"),
		BlocklistPath:     envOr("BLOCKLIST_PATH", "/etc/gumshoe/blocklist.txt"),
		CertPath:          envOr("MITM_CERT_PATH", ""),
		StreamLargeBodies: envInt64("MITM_STREAM_LARGE_BODIES", 5*1024*1024),
		SSLInsecure:       os.Getenv("MITM_SSL_INSECURE") == "true",
		Source:            envOr("MITM_SOURCE", "go-mitmproxy"),
		CaptureDefault:    os.Getenv("MITM_CAPTURE_DEFAULT") == "true",
	}
}

func envOr(key string, fallback string) string {
	value := os.Getenv(key)
	if value == "" {
		return fallback
	}
	return value
}

func envInt64(key string, fallback int64) int64 {
	value := os.Getenv(key)
	if value == "" {
		return fallback
	}

	var parsed int64
	for _, ch := range value {
		if ch < '0' || ch > '9' {
			return fallback
		}
		parsed = parsed*10 + int64(ch-'0')
	}

	return parsed
}
