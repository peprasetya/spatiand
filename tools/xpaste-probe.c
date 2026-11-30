// An X11 window that pastes the clipboard several times over, and says what each paste gave.
//
// Written for one fault (2026-11-30): through Xwayland, an X11 application could paste what a
// Wayland client or a session held only once. Its second request from the same window was
// answered at once with a refusal meant for the first, already finished (smithay 0.7.0; see
// third_party/smithay/PATCHES.md). SpatiWorld asks three ways in turn -- UTF8_STRING,
// COMPOUND_TEXT, STRING -- so after its first paste every one of them was refused.
//
// This asks as SpatiWorld does (delete the property, convert, wait a second for the
// SelectionNotify), `rounds` times, each round trying the three targets until one gives text.
//
//   cc -o xpaste-probe tools/xpaste-probe.c -lX11
//   DISPLAY=:N ./xpaste-probe [rounds]
//
// Prints one line a round, "round 2: UTF8_STRING gave 12 bytes: hello, world" or
// "round 2: nothing (UTF8_STRING refused, COMPOUND_TEXT refused, STRING refused)", and exits 0
// only when every round's first target gave text.
#include <X11/Xatom.h>
#include <X11/Xlib.h>
#include <poll.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>

static double now(void) {
    struct timespec t;
    clock_gettime(CLOCK_MONOTONIC, &t);
    return t.tv_sec + t.tv_nsec / 1e9;
}

// 1 with the text in `out`, 0 refused, -1 no answer in a second.
static int ask(Display *d, Window w, Atom selection, Atom target, Atom property, char *out, size_t cap) {
    XDeleteProperty(d, w, property);
    XFlush(d);
    XConvertSelection(d, selection, target, property, w, CurrentTime);
    XFlush(d);
    double end = now() + 1.0;
    for (;;) {
        while (XPending(d)) {
            XEvent e;
            XNextEvent(d, &e);
            if (e.type != SelectionNotify || e.xselection.requestor != w) continue;
            if (e.xselection.property == None) return 0;
            Atom type;
            int format;
            unsigned long n, left;
            unsigned char *data = NULL;
            XGetWindowProperty(d, w, property, 0, 1 << 20, False, AnyPropertyType, &type, &format, &n, &left, &data);
            size_t len = data ? (n < cap - 1 ? n : cap - 1) : 0;
            if (data) memcpy(out, data, len);
            out[len] = 0;
            if (data) XFree(data);
            return 1;
        }
        double left = end - now();
        if (left <= 0) return -1;
        struct pollfd p = {ConnectionNumber(d), POLLIN, 0};
        poll(&p, 1, (int)(left * 1000));
    }
}

int main(int argc, char **argv) {
    int rounds = argc > 1 ? atoi(argv[1]) : 3;
    Display *d = XOpenDisplay(NULL);
    if (!d) { fprintf(stderr, "no display\n"); return 2; }
    Window w = XCreateSimpleWindow(d, DefaultRootWindow(d), 0, 0, 200, 100, 0, 0, 0);
    Atom clipboard = XInternAtom(d, "CLIPBOARD", False), property = XInternAtom(d, "PVT_PASTE_BUFFER", False);
    const char *names[3] = {"UTF8_STRING", "COMPOUND_TEXT", "STRING"};
    Atom targets[3] = {XInternAtom(d, names[0], False), XInternAtom(d, names[1], False), XA_STRING};
    int bad = 0;
    for (int r = 1; r <= rounds; r++) {
        char text[4096], why[256] = "";
        int got = -1;
        for (int t = 0; t < 3 && got < 0; t++) {
            int a = ask(d, w, clipboard, targets[t], property, text, sizeof text);
            if (a == 1 && text[0]) { got = t; break; }
            snprintf(why + strlen(why), sizeof why - strlen(why), "%s%s %s", t ? ", " : "", names[t],
                     a == 1 ? "empty" : a == 0 ? "refused" : "unanswered");
        }
        if (got >= 0) printf("round %d: %s gave %zu bytes: %s%s%s\n", r, names[got], strlen(text), text, why[0] ? "  after " : "", why);
        else printf("round %d: nothing (%s)\n", r, why);
        if (got != 0) bad = 1;
        fflush(stdout);
        struct timespec nap = {0, 300 * 1000 * 1000};
        nanosleep(&nap, NULL);
    }
    return bad;
}
