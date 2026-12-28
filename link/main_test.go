package main

import (
	"io"
	"net"
	"testing"
	"time"
)

func TestRelay(t *testing.T) {
	l, err := net.Listen("tcp4", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	defer l.Close()
	go func() {
		d, e := l.Accept()
		if e != nil {
			return
		}
		defer d.Close()
		io.Copy(d, d)
	}()
	a, b := net.Pipe()
	defer b.Close()
	b.SetDeadline(time.Now().Add(4 * time.Second))
	go relay(a, l.Addr().String())
	if _, err = b.Write([]byte("game")); err != nil {
		t.Fatal(err)
	}
	buf := make([]byte, 4)
	if _, err = io.ReadFull(b, buf); err != nil || string(buf) != "game" {
		t.Fatal("relay failed")
	}
}
