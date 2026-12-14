package main

import (
	"bufio"
	"context"
	"errors"
	"fmt"
	"golang.org/x/net/proxy"
	"net"
	"net/http"
	"time"
)

type tunnel struct {
	net.Conn
	reader *bufio.Reader
}

func (conn tunnel) Read(buffer []byte) (int, error) { return conn.reader.Read(buffer) }

func (host Host) dial(network, address string) (net.Conn, error) {
	ctx, cancel := context.WithTimeout(context.Background(), 12*time.Second)
	defer cancel()
	dialer := &net.Dialer{}
	if host.Proxy == "" {
		return dialer.DialContext(ctx, network, address)
	}
	_, service, err := net.SplitHostPort(address)
	if err != nil {
		return nil, err
	}
	address = net.JoinHostPort(host.Host, service)
	switch host.Proxy {
	case "SOCKS5":
		socks, err := proxy.SOCKS5("tcp", host.ProxyAddr, nil, dialer)
		if err != nil {
			return nil, err
		}
		return socks.(proxy.ContextDialer).DialContext(ctx, "tcp", address)
	case "HTTP CONNECT":
		socket, err := dialer.DialContext(ctx, "tcp", host.ProxyAddr)
		if err != nil {
			return nil, err
		}
		deadline, _ := ctx.Deadline()
		socket.SetDeadline(deadline)
		if _, err = fmt.Fprintf(socket, "CONNECT %s HTTP/1.1\r\nHost: %s\r\n\r\n", address, address); err != nil {
			socket.Close()
			return nil, err
		}
		reader := bufio.NewReader(socket)
		response, err := http.ReadResponse(reader, &http.Request{Method: "CONNECT"})
		if err != nil {
			socket.Close()
			return nil, err
		}
		if response.StatusCode != 200 {
			socket.Close()
			return nil, fmt.Errorf("HTTP 代理拒绝连接 (%d)", response.StatusCode)
		}
		socket.SetDeadline(time.Time{})
		return tunnel{socket, reader}, nil
	default:
		return nil, errors.New("不支持的代理类型")
	}
}
