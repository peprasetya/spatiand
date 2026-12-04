package main

import (
	"fmt"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	goruntime "runtime"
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

// With no runtime folder, where the service is is written in a folder of its own, made 0700 and
// used only while it is this user's alone; and only a file of this user's alone is read for it.
func TestWhereTheServiceIsIsThisUsersAlone(t *testing.T) {
	me := os.Geteuid()
	temp := t.TempDir()
	if got, _ := runtimeFileIn("/run/user/7", temp, me); got != "/run/user/7/spatiand-storage.json" {
		t.Errorf("the runtime folder: %s", got)
	}
	own := filepath.Join(temp, fmt.Sprintf("spatiand-storage-%d", me))
	if goruntime.GOOS == "darwin" {
		if got, _ := runtimeFileIn("", temp, me); got != filepath.Join(temp, placeFile) {
			t.Errorf("the Mac's TMPDIR: %s", got)
		}
	} else {
		got, err := runtimeFileIn("", temp, me)
		if err != nil || got != filepath.Join(own, placeFile) {
			t.Fatalf("its own folder: %s %v", got, err)
		}
		if info, _ := os.Stat(own); info.Mode().Perm() != 0o700 {
			t.Errorf("made %o", info.Mode().Perm())
		}
		if _, err := runtimeFileIn("", temp, me+1); err == nil {
			t.Error("another user's folder of that name is used")
		}
		for _, open := range []os.FileMode{0o777 | os.ModeSticky, 0o755} {
			os.Chmod(own, open)
			if _, err := runtimeFileIn("", temp, me); err == nil {
				t.Errorf("a folder open to others (%v) is used", open)
			}
		}
		os.Chmod(own, 0o700)
		os.Remove(own)
		elsewhere := filepath.Join(temp, "elsewhere")
		os.Mkdir(elsewhere, 0o700)
		os.Symlink(elsewhere, own)
		if _, err := runtimeFileIn("", temp, me); err == nil {
			t.Error("a link is used")
		}
	}
	file := filepath.Join(temp, "place.json")
	os.WriteFile(file, []byte(`{"port":1}`), 0o600)
	if _, err := readOwn(file, me); err != nil {
		t.Errorf("this user's own file: %v", err)
	}
	if _, err := readOwn(file, me+1); err == nil {
		t.Error("another user's file is read")
	}
	os.Chmod(file, 0o644)
	if _, err := readOwn(file, me); err == nil {
		t.Error("a file open to others is read")
	}
	os.Chmod(file, 0o600)
	link := filepath.Join(temp, "link.json")
	os.Symlink(file, link)
	if _, err := readOwn(link, me); err == nil {
		t.Error("a link is read")
	}
}
