// Pure: assembles the lines that arrive on the USB serial port, both the text
// commands and the usage payloads (one JSON object a line, docs/protocol.md
// "USB serial data"). A line that doesn't fit is dropped whole: a truncated
// payload or command must never run.
#pragma once
#include <stddef.h>
#include <stdint.h>

// The longest payload the app writes is 500 bytes.
#define SERIAL_LINE_SIZE 512

// How long after the last `ping` or payload the computer counts as connected
// over USB. The app pings every 5 s.
#define SERIAL_LINK_TIMEOUT_MS 20000u

struct SerialLine {
    char   buf[SERIAL_LINE_SIZE];
    size_t len;
    bool   overflow;
};

// Feed one byte. The finished line, without its terminator, or nullptr while
// there is none; it is valid until the next call.
static inline const char* serial_line_push(SerialLine* l, char c) {
    if (c == '\n' || c == '\r') {
        const bool drop = l->overflow || l->len == 0;
        if (!drop) l->buf[l->len] = '\0';
        l->len = 0;
        l->overflow = false;
        return drop ? nullptr : l->buf;
    }
    if (l->len < SERIAL_LINE_SIZE - 1) l->buf[l->len++] = c;
    else l->overflow = true;
    return nullptr;
}
