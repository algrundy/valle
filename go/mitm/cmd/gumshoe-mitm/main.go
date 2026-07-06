package main

import (
	"log"

	"gumshoe/go/mitm/internal/mitm"

	"github.com/lqqyt2423/go-mitmproxy/proxy"
)

func main() {
	cfg := mitm.LoadConfig()

	blocklist, err := mitm.LoadBlocklist(cfg.BlocklistPath)
	if err != nil {
		log.Fatalf("load blocklist: %v", err)
	}

	emitter := mitm.NewEmitter(cfg.CaptureCoreAddr, cfg.Source)
	addon := mitm.NewAddon(emitter, blocklist, cfg.CaptureDefault)
	addon.StartSession()

	opts := &proxy.Options{
		Addr:              cfg.ProxyAddr,
		StreamLargeBodies: cfg.StreamLargeBodies,
		SslInsecure:       cfg.SSLInsecure,
		CaRootPath:        cfg.CertPath,
	}

	p, err := proxy.NewProxy(opts)
	if err != nil {
		log.Fatalf("new proxy: %v", err)
	}

	p.AddAddon(addon)

	log.Printf("gumshoe-mitm listening addr=%s capture_core=%s session=%s", cfg.ProxyAddr, cfg.CaptureCoreAddr, emitter.SessionID())
	if err := p.Start(); err != nil {
		log.Fatal(err)
	}
}
