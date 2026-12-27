package main

import (
	"net"
	"os"
	"syscall"
	"unsafe"
)

// captureRestarts says that the capture program can be started again in the
// middle of a session, to get a keyframe and another bitrate. The Linux
// capture programs have no other way to ask for either.
const captureRestarts = true

// captureCommands is false on Linux: its capture programs take no commands.
const captureCommands = false

const (
	tcpNotsentLowat = 25     // TCP_NOTSENT_LOWAT
	siocOutqNsd     = 0x894B // SIOCOUTQNSD: bytes not sent yet
	fSetPipeSz      = 1031   // F_SETPIPE_SZ
	fGetPipeSz      = 1032   // F_GETPIPE_SZ
	pipeSize        = 1 << 20
	fionread        = 0x541B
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
	var n int32
	rc.Control(func(fd uintptr) {
		syscall.Syscall(syscall.SYS_IOCTL, fd, siocOutqNsd, uintptr(unsafe.Pointer(&n)))
	})
	return int(n)
}

// growPipe gives the pipe from a capture program room for a whole frame,
// and reports whether it has it.
func growPipe(f *os.File) bool {
	if f == nil {
		return false
	}
	rc, err := f.SyscallConn()
	if err != nil {
		return false
	}
	var size uintptr
	rc.Control(func(fd uintptr) {
		size, _, _ = syscall.Syscall(syscall.SYS_FCNTL, fd, fSetPipeSz, pipeSize)
		if int(size) < pipeSize {
			size, _, _ = syscall.Syscall(syscall.SYS_FCNTL, fd, fGetPipeSz, 0)
		}
	})
	return int(size) >= pipeSize
}

// pipeEmpty reports whether everything written to the pipe has been read.
func pipeEmpty(f *os.File) bool {
	if f == nil {
		return false
	}
	rc, err := f.SyscallConn()
	if err != nil {
		return false
	}
	n, ok := int32(0), false
	rc.Control(func(fd uintptr) {
		_, _, e := syscall.Syscall(syscall.SYS_IOCTL, fd, fionread, uintptr(unsafe.Pointer(&n)))
		ok = e == 0
	})
	return ok && n == 0
}
