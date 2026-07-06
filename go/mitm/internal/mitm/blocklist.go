package mitm

import (
	"bufio"
	"os"
	"strings"
)

type Blocklist struct {
	rules []string
}

func LoadBlocklist(path string) (*Blocklist, error) {
	file, err := os.Open(path)
	if err != nil {
		if os.IsNotExist(err) {
			return &Blocklist{}, nil
		}
		return nil, err
	}
	defer file.Close()

	rules := make([]string, 0)
	scanner := bufio.NewScanner(file)
	for scanner.Scan() {
		line := strings.TrimSpace(scanner.Text())
		if line == "" || strings.HasPrefix(line, "#") {
			continue
		}
		rules = append(rules, normalizeHost(line))
	}

	if err := scanner.Err(); err != nil {
		return nil, err
	}

	return &Blocklist{rules: rules}, nil
}

func (b *Blocklist) Blocked(host string) bool {
	host = normalizeHost(host)
	if host == "" {
		return false
	}

	for _, rule := range b.rules {
		if host == rule || strings.HasSuffix(host, "."+rule) {
			return true
		}
	}

	return false
}

func normalizeHost(host string) string {
	host = strings.TrimSpace(strings.ToLower(host))
	host = strings.TrimPrefix(host, "http://")
	host = strings.TrimPrefix(host, "https://")
	if slash := strings.IndexByte(host, '/'); slash >= 0 {
		host = host[:slash]
	}
	if colon := strings.LastIndexByte(host, ':'); colon >= 0 {
		maybePort := host[colon+1:]
		if allDigits(maybePort) {
			host = host[:colon]
		}
	}
	return strings.Trim(host, ".")
}

func allDigits(s string) bool {
	if s == "" {
		return false
	}
	for _, ch := range s {
		if ch < '0' || ch > '9' {
			return false
		}
	}
	return true
}
