// Private TCP endpoint for the local Minecraft server only.
package main

import (
	"context"
	"fmt"
	"io"
	"net"
	"os"
	"regexp"
	"tailscale.com/tsnet"
	"time"
)

var login = regexp.MustCompile("https://login[.]tailscale[.]com/a/[a-zA-Z0-9_-]+")

func relay(c net.Conn, target string) {
	defer c.Close()
	d, err := net.DialTimeout("tcp4", target, 5*time.Second)
	if err != nil {
		return
	}
	defer d.Close()
	go func() { io.Copy(d, c); d.Close() }()
	io.Copy(c, d)
}
func main() {
	if len(os.Args) != 2 || !net.ParseIP(os.Args[1]).IsPrivate() {
		os.Exit(2)
	}
	target := net.JoinHostPort(os.Args[1], "25565")
	go func() { io.Copy(io.Discard, os.Stdin); os.Exit(0) }()
	srv := &tsnet.Server{Dir: ".", Hostname: "blockport", Logf: func(string, ...any) {}, UserLogf: func(f string, a ...any) {
		if u := login.FindString(fmt.Sprintf(f, a...)); u != "" {
			fmt.Println(u)
		}
	}}
	defer srv.Close()
	ctx, cancel := context.WithTimeout(context.Background(), 6*time.Minute)
	defer cancel()
	if _, err := srv.Up(ctx); err != nil {
		return
	}
	l, err := srv.Listen("tcp", ":25565")
	if err != nil {
		return
	}
	defer l.Close()
	ip, _ := srv.TailscaleIPs()
	if !ip.Is4() {
		return
	}
	fmt.Println(ip.String())
	slots := make(chan struct{}, 8)
	for {
		c, e := l.Accept()
		if e != nil {
			return
		}
		select {
		case slots <- struct{}{}:
			go func() { defer func() { <-slots }(); relay(c, target) }()
		default:
			c.Close()
		}
	}
}
