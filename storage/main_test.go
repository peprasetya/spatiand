package main

import (
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"
)

// A file a browser runs script in comes sandboxed, and nothing comes to be sniffed: a page kept
// on a remote and opened by its address could otherwise make the control calls with the
// password its address carries.
func TestTheNetworkFolderServesNothingThatRunsScript(t *testing.T) {
	for kind, sandboxed := range map[string]bool{
		"text/html; charset=utf-8":  true,
		"application/xhtml+xml":     true,
		"image/svg+xml":             true,
		"text/xml":                  true,
		"application/atom+xml":      true,
		"application/rss+xml":       true,
		"multipart/related":         true,
		"":                          true,
		"image/jpeg":                true,
		"video/mp4":                 true,
		"text/plain; charset=utf-8": true,
		"application/pdf":           false,
		"Application/PDF":           false,
	} {
		recorder := httptest.NewRecorder()
		w := &scriptless{ResponseWriter: recorder}
		w.Header().Set("Content-Type", kind)
		w.Write([]byte("x"))
		if got := recorder.Header().Get("Content-Security-Policy") == "sandbox"; got != sandboxed {
			t.Errorf("%q: sandboxed %v, wanted %v", kind, got, sandboxed)
		}
		if recorder.Header().Get("X-Content-Type-Options") != "nosniff" {
			t.Errorf("%q: sniffing not refused", kind)
		}
	}
}

// The control calls are POSTed JSON only: a GET or a form's POST, which a page elsewhere can make
// a browser send, is refused before anything is done.
func TestTheControlCallsArePostedJSONOnly(t *testing.T) {
	s := &service{token: "t"}
	for _, c := range []struct {
		method, path, kind string
		refused            bool
	}{
		{"GET", "/rc/core/quit", "", true},
		{"POST", "/rc/core/quit", "text/plain", true},
		{"POST", "/rc/core/quit", "application/x-www-form-urlencoded", true},
		{"GET", "/import", "", true},
		{"POST", "/import", "multipart/form-data; boundary=x", true},
		{"GET", "/ping", "", false},
	} {
		r := httptest.NewRequest(c.method, c.path, strings.NewReader(""))
		r.SetBasicAuth("spatiand", "t")
		if c.kind != "" {
			r.Header.Set("Content-Type", c.kind)
		}
		recorder := httptest.NewRecorder()
		s.ServeHTTP(recorder, r)
		if refused := recorder.Code == http.StatusMethodNotAllowed; refused != c.refused {
			t.Errorf("%s %s (%q): refused %v, wanted %v (%d)", c.method, c.path, c.kind, refused, c.refused, recorder.Code)
		}
	}
	if !postedJSON(func() *http.Request {
		r := httptest.NewRequest("POST", "/rc/core/version", strings.NewReader("{}"))
		r.Header.Set("Content-Type", "application/json; charset=utf-8")
		return r
	}()) {
		t.Error("a POST of JSON, as Spatiand's own programs send, is let through")
	}
}
