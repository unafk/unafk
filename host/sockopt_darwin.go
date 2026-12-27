package main

import (
	"net"
	"os"
	"syscall"
)

// captureRestarts is false on macOS: unafk-capture takes too long to start
// to be restarted for a keyframe. It is asked for one instead.
const captureRestarts = false

// captureCommands says that the capture program takes commands on its
// standard input: a keyframe, another bitrate (see captureCommand).
const captureCommands = true

const (
	tcpNotsentLowat = 0x201  // TCP_NOTSENT_LOWAT
	soNwrite        = 0x1024 // SO_NWRITE: bytes not sent yet
)

func rawConn(conn net.Conn) (syscall.RawConn, bool) {
	sc, ok := conn.(syscall.Conn)
	if !ok {
		return nil, false
	}
	rc, err := sc.SyscallConn()
	return rc, err == nil
}

// setUnsentLowat makes writes wait once the kernel holds this much data it
// has not sent yet, instead of taking megabytes that then arrive late.
func setUnsentLowat(conn net.Conn, bytes int) error {
	rc, ok := rawConn(conn)
	if !ok {
		return nil
	}
	var err error
	rc.Control(func(fd uintptr) {
		err = syscall.SetsockoptInt(int(fd), syscall.IPPROTO_TCP, tcpNotsentLowat, bytes)
	})
	return err
}

// unsentBytes is how much the kernel holds for conn that it has not sent yet.
func unsentBytes(conn net.Conn) int {
	rc, ok := rawConn(conn)
	if !ok {
		return 0
	}
	n := 0
	rc.Control(func(fd uintptr) {
		n, _ = syscall.GetsockoptInt(int(fd), syscall.SOL_SOCKET, soNwrite)
	})
	return n
}

// growPipe and pipeEmpty are for capture programs that do not end their
// frames with a delimiter. unafk-capture does.
func growPipe(*os.File) bool { return false }

func pipeEmpty(*os.File) bool { return false }
