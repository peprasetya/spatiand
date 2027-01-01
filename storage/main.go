// spatiand-storage: Spatiand's storage service.
//
// rclone, linked in as a library (docs/spatiand-apps.md): every backend rclone has, and the
// list of remotes, held by one process that every Spatiand application asks for files. It
// answers on 127.0.0.1 only, behind a token, in two ways:
//
//	/rc/<method>        rclone's own remote-control calls, JSON in and out: listing,
//	                    copying, moving, deleting, and setting remotes up (config/create and
//	                    its questions, one at a time, as `rclone config` asks them)
//	/dav/<remote>/...   each remote as WebDAV, for files to be streamed by a Spatiand
//	                    application and for a native application to reach a remote as a
//	                    network folder
//
// Nothing is kept on disk but the list of remotes: rclone's file cache is off, so a file is
// read from its remote as it is wanted and written to it as it is written.
//
// Where it is to be found -- its port and token -- is written to
// $XDG_RUNTIME_DIR/spatiand-storage.json (with none, a folder of its own in the temporary folder,
// this user's alone: runtimeFile) for the applications to read. A second start finds the first
// running and goes.
package main

import (
	"context"
	"crypto/rand"
	"encoding/hex"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"log"
	"net"
	"net/http"
	"os"
	"path/filepath"
	goruntime "runtime"
	"sort"
	"strings"
	"sync"
	"syscall"
	"time"

	"golang.org/x/net/webdav"

	_ "github.com/rclone/rclone/backend/all"   // every backend rclone has
	_ "github.com/rclone/rclone/fs/operations" // operations/* calls
	_ "github.com/rclone/rclone/fs/sync"       // sync/* calls

	"github.com/rclone/rclone/fs"
	"github.com/rclone/rclone/fs/cache"
	"github.com/rclone/rclone/fs/config"
	"github.com/rclone/rclone/fs/rc"
	"github.com/rclone/rclone/fs/rc/jobs"
	"github.com/rclone/rclone/librclone/librclone"
	"github.com/rclone/rclone/vfs"
	"github.com/rclone/rclone/vfs/vfscommon"
)

// The port asked for first, so that a network folder added to a native file manager keeps
// working from one session to the next; any free one if it is taken.
const preferredPort = 47731

type place struct {
	Port  int    `json:"port"`
	Token string `json:"token"`
	Pid   int    `json:"pid"`
	// The address a native application is given, with the user name and token in it.
	Dav string `json:"dav"`
	// The program this is, and its size and time: an application installed beside a newer one
	// replaces this service rather than keep speaking to it (crates/spatiand-storage).
	Program string `json:"program"`
	Stamp   string `json:"stamp"`
}

// programStamp says which program this is and which build of it: its size and modification time.
func programStamp() (string, string) {
	exe, err := os.Executable()
	if err != nil {
		return "", ""
	}
	if real, err := filepath.EvalSymlinks(exe); err == nil {
		exe = real
	}
	info, err := os.Stat(exe)
	if err != nil {
		return exe, ""
	}
	return exe, fmt.Sprintf("%d-%d", info.Size(), info.ModTime().UnixNano())
}

// runtimeFile is where this service writes down where it is: $XDG_RUNTIME_DIR, the user's own;
// else on the Mac the user's own temporary folder ($TMPDIR, private there); else a folder of the
// service's own in the temporary folder, this user's alone (ownFolder). Never the temporary
// folder itself, as until 2026-12-04: any user could write the file there first, naming a
// service of theirs -- sent every file an application asks for -- and a process of this user's,
// which an application would stop as an older service (crates/spatiand-storage).
func runtimeFile() (string, error) {
	return runtimeFileIn(os.Getenv("XDG_RUNTIME_DIR"), os.TempDir(), os.Geteuid())
}

const placeFile = "spatiand-storage.json"

func runtimeFileIn(runtimeDir, temp string, uid int) (string, error) {
	if runtimeDir != "" {
		return filepath.Join(runtimeDir, placeFile), nil
	}
	if goruntime.GOOS == "darwin" {
		return filepath.Join(temp, placeFile), nil
	}
	dir := filepath.Join(temp, fmt.Sprintf("spatiand-storage-%d", uid))
	if err := ownFolder(dir, uid); err != nil {
		return "", err
	}
	return filepath.Join(dir, placeFile), nil
}

// ownFolder makes dir (0700) if it is not there, and errs unless it is uid's alone: one of its
// name another user made first, one open to others, or a link, is not used.
func ownFolder(dir string, uid int) error {
	os.Mkdir(dir, 0o700)
	refused := func(why string) error {
		return fmt.Errorf("XDG_RUNTIME_DIR is not set, and %s %s: not a folder of this user's alone to use instead", dir, why)
	}
	info, err := os.Lstat(dir)
	if err != nil {
		return refused(err.Error())
	}
	if !info.IsDir() {
		return refused("is not a folder")
	}
	if why := alone(info, uid); why != "" {
		return refused(why)
	}
	return nil
}

// alone says why a file is not uid's alone -- another's, or open to others -- or "" if it is.
func alone(info os.FileInfo, uid int) string {
	st, ok := info.Sys().(*syscall.Stat_t)
	if !ok {
		return "has no owner to tell"
	}
	if int(st.Uid) != uid {
		return fmt.Sprintf("is user %d's", st.Uid)
	}
	if info.Mode().Perm()&0o077 != 0 {
		return fmt.Sprintf("is open to other users (mode %o)", info.Mode().Perm())
	}
	return ""
}

// readOwn reads the file at path if it is uid's alone and not a link: anyone else's is not taken
// for where a service is.
func readOwn(path string, uid int) ([]byte, error) {
	f, err := os.OpenFile(path, os.O_RDONLY|syscall.O_NOFOLLOW, 0)
	if err != nil {
		return nil, err
	}
	defer f.Close()
	info, err := f.Stat()
	if err != nil {
		return nil, err
	}
	why := alone(info, uid)
	if !info.Mode().IsRegular() {
		why = "is not a file"
	}
	if why != "" {
		return nil, fmt.Errorf("%s %s: not taken for where the service is", path, why)
	}
	return io.ReadAll(io.LimitReader(f, 1<<16))
}

// Where Spatiand keeps every application's settings (spatiand_app::config): `apps/` is what
// every paired machine shares, `local/` this machine's own.
func spatiandConfig() string {
	base := os.Getenv("XDG_CONFIG_HOME")
	if base == "" || !filepath.IsAbs(base) {
		home, err := os.UserHomeDir()
		if err != nil || home == "" {
			home = os.TempDir()
		}
		base = filepath.Join(home, ".config")
	}
	if named := os.Getenv("SPATIAND_APPS_CONFIG"); named != "" {
		return named
	}
	return filepath.Join(base, "spatiand")
}

// The remotes: shared with every paired machine. Moved here from where an earlier build kept
// them, the first time.
func configPath() string {
	if named := os.Getenv("SPATIAND_STORAGE_CONFIG"); named != "" {
		return named
	}
	path := filepath.Join(spatiandConfig(), "apps", "storage", "remotes.conf")
	adopt(path, filepath.Join(spatiandConfig(), "rclone.conf"))
	return path
}

// The token native applications are let in with: this machine's own.
func tokenPath() string {
	if named := os.Getenv("SPATIAND_STORAGE_CONFIG"); named != "" {
		return filepath.Join(filepath.Dir(named), "storage.token")
	}
	path := filepath.Join(spatiandConfig(), "local", "storage.token")
	adopt(path, filepath.Join(spatiandConfig(), "storage.token"))
	return path
}

func adopt(path, legacy string) {
	os.MkdirAll(filepath.Dir(path), 0o700)
	if _, err := os.Stat(path); os.IsNotExist(err) {
		if _, err := os.Stat(legacy); err == nil {
			os.Rename(legacy, path)
		}
	}
}

// turn is this service's turn to start, held until the function it returns is called: a lock beside
// the file that says where the service is, let go of by the system if the program ends. Two started
// at the same moment each found no other, and both stayed: one of them on a port of its own, named
// nowhere once the other had written the file. Not the applications' lock, which the one that starts
// a service holds until the service answers (crates/spatiand-storage). Waited for no longer than
// another's start can take; without it the service starts all the same.
func turn(file string, wait time.Duration) func() {
	lock, err := os.OpenFile(strings.TrimSuffix(file, ".json")+".starting", os.O_CREATE|os.O_WRONLY|syscall.O_NOFOLLOW, 0o600)
	if err != nil {
		log.Printf("the lock for starting: %v", err)
		return func() {}
	}
	held := make(chan error, 1)
	go func() {
		for {
			err := syscall.Flock(int(lock.Fd()), syscall.LOCK_EX)
			if err != syscall.EINTR {
				held <- err
				return
			}
		}
	}()
	select {
	case err := <-held:
		if err != nil {
			log.Printf("the lock for starting: %v", err)
		}
		return func() { lock.Close() }
	case <-time.After(wait):
		log.Print("another start of this service has not ended: starting all the same")
		// Closed once it is had: a file is not closed under the call that waits on it.
		go func() {
			<-held
			lock.Close()
		}()
		return func() {}
	}
}

// alreadyRunning says whether the service named in the runtime file answers.
func alreadyRunning(file string) bool {
	raw, err := readOwn(file, os.Geteuid())
	if err != nil {
		if !os.IsNotExist(err) {
			log.Print(err)
		}
		return false
	}
	var p place
	if json.Unmarshal(raw, &p) != nil || p.Port == 0 {
		return false
	}
	client := http.Client{Timeout: time.Second}
	req, _ := http.NewRequest("GET", fmt.Sprintf("http://127.0.0.1:%d/ping", p.Port), nil)
	req.SetBasicAuth("spatiand", p.Token)
	resp, err := client.Do(req)
	if err != nil {
		return false
	}
	resp.Body.Close()
	return resp.StatusCode == 200
}

// Each remote's files, as rclone's virtual file system over it: made when first asked for,
// forgotten when the remotes change.
type vfses struct {
	sync.Mutex
	byRemote map[string]*vfs.VFS
}

func (v *vfses) get(ctx context.Context, remote string) (*vfs.VFS, error) {
	v.Lock()
	defer v.Unlock()
	if got, ok := v.byRemote[remote]; ok {
		return got, nil
	}
	if _, err := config.FileGetValue(remote, "type"); !err {
		return nil, fs.ErrorDirNotFound
	}
	f, err := cache.Get(ctx, remote+":")
	if err != nil && !errors.Is(err, fs.ErrorIsFile) {
		return nil, err
	}
	opt := vfscommon.Opt
	// No copy of anything on disk: read from the remote as it is read, written to it as it
	// is written.
	opt.CacheMode = vfscommon.CacheModeOff
	opt.DirCacheTime = fs.Duration(30 * time.Second)
	// rclone keeps the request's settings from ctx but not its cancellation, so the VFS
	// outlives the request that made it.
	made := vfs.New(ctx, f, &opt)
	v.byRemote[remote] = made
	return made, nil
}

func (v *vfses) forget() {
	v.Lock()
	defer v.Unlock()
	for _, each := range v.byRemote {
		each.Shutdown()
	}
	v.byRemote = map[string]*vfs.VFS{}
	cache.Clear()
}

// davFS is one remote as a webdav.FileSystem.
type davFS struct{ vfs *vfs.VFS }

func (d davFS) Mkdir(ctx context.Context, name string, perm os.FileMode) error {
	return d.vfs.Mkdir(name, perm)
}

func (d davFS) OpenFile(ctx context.Context, name string, flag int, perm os.FileMode) (webdav.File, error) {
	h, err := d.vfs.OpenFile(name, flag, perm)
	if err != nil {
		return nil, err
	}
	return h, nil
}

func (d davFS) RemoveAll(ctx context.Context, name string) error {
	node, err := d.vfs.Stat(name)
	if err != nil {
		return err
	}
	return node.RemoveAll()
}

func (d davFS) Rename(ctx context.Context, oldName, newName string) error {
	return d.vfs.Rename(oldName, newName)
}

func (d davFS) Stat(ctx context.Context, name string) (os.FileInfo, error) {
	return d.vfs.Stat(name)
}

type service struct {
	token string
	vfses vfses
	locks webdav.LockSystem
	// The control calls running that their caller named (the Spatiand-Call header), by that
	// name: what /call-off can stop. A *running each.
	calls sync.Map
}

// A control call that can be called off: its context's cancel, and which call it is.
type running struct {
	cancel context.CancelFunc
	method string
}

func (s *service) authorised(r *http.Request) bool {
	if user, pass, ok := r.BasicAuth(); ok && user == "spatiand" && pass == s.token {
		return true
	}
	return r.URL.Query().Get("token") == s.token
}

// The remotes in the user's own rclone, copied in: a remote set up once with `rclone config`
// is not set up again. Those already here by the same name are left as they are.
func importRemotes(from string) ([]string, error) {
	raw, err := os.ReadFile(from)
	if err != nil {
		return nil, err
	}
	var copied []string
	section := ""
	values := map[string]map[string]string{}
	order := []string{}
	for _, line := range strings.Split(string(raw), "\n") {
		line = strings.TrimSpace(line)
		if line == "" || strings.HasPrefix(line, "#") || strings.HasPrefix(line, ";") {
			continue
		}
		if strings.HasPrefix(line, "[") && strings.HasSuffix(line, "]") {
			section = strings.TrimSpace(line[1 : len(line)-1])
			if _, ok := values[section]; !ok {
				values[section] = map[string]string{}
				order = append(order, section)
			}
			continue
		}
		if section == "" {
			continue
		}
		if key, value, ok := strings.Cut(line, "="); ok {
			values[section][strings.TrimSpace(key)] = strings.TrimSpace(value)
		}
	}
	have := map[string]bool{}
	for _, name := range config.FileSections() {
		have[name] = true
	}
	for _, name := range order {
		if have[name] || values[name]["type"] == "" {
			continue
		}
		keys := make([]string, 0, len(values[name]))
		for key := range values[name] {
			keys = append(keys, key)
		}
		sort.Strings(keys)
		for _, key := range keys {
			config.FileSetValue(name, key, values[name][key])
		}
		copied = append(copied, name)
	}
	if len(copied) > 0 {
		config.SaveConfig()
	}
	return copied, nil
}

func (s *service) ServeHTTP(w http.ResponseWriter, r *http.Request) {
	if !s.authorised(r) {
		w.Header().Set("WWW-Authenticate", `Basic realm="Spatiand storage"`)
		http.Error(w, "who are you?", http.StatusUnauthorized)
		return
	}
	// The control calls are asked as Spatiand's own programs ask them: POSTed, as JSON. A page
	// elsewhere can make a browser that knows the password send a GET or a form's POST here,
	// but not JSON without the browser asking first, which this service never answers.
	if (r.URL.Path == "/import" || r.URL.Path == "/call-off" || strings.HasPrefix(r.URL.Path, "/rc/")) && !postedJSON(r) {
		http.Error(w, "the control calls are POSTed as JSON", http.StatusMethodNotAllowed)
		return
	}
	switch {
	case r.URL.Path == "/ping":
		io.WriteString(w, "spatiand-storage\n")
	case r.URL.Path == "/import":
		home, _ := os.UserHomeDir()
		from := r.URL.Query().Get("from")
		if from == "" {
			from = filepath.Join(home, ".config", "rclone", "rclone.conf")
		}
		copied, err := importRemotes(from)
		w.Header().Set("Content-Type", "application/json")
		if err != nil {
			w.WriteHeader(http.StatusNotFound)
			json.NewEncoder(w).Encode(map[string]string{"error": err.Error()})
			return
		}
		s.vfses.forget()
		if copied == nil {
			copied = []string{}
		}
		json.NewEncoder(w).Encode(map[string][]string{"copied": copied})
	case r.URL.Path == "/call-off":
		var asked struct {
			Call string `json:"call"`
		}
		json.NewDecoder(io.LimitReader(r.Body, 4096)).Decode(&asked)
		found, _ := s.calls.Load(asked.Call)
		if call, ok := found.(*running); ok && asked.Call != "" {
			call.cancel()
			if call.method == "config/create" {
				callOffSignIn()
			}
		}
		w.Header().Set("Content-Type", "application/json")
		json.NewEncoder(w).Encode(map[string]bool{"called_off": found != nil})
	case strings.HasPrefix(r.URL.Path, "/rc/"):
		method := strings.TrimPrefix(r.URL.Path, "/rc/")
		body, _ := io.ReadAll(io.LimitReader(r.Body, 16<<20))
		input := strings.TrimSpace(string(body))
		if input == "" {
			input = "{}"
		}
		// Called off when its caller goes (the connection closed) or asks (/call-off), as a
		// remote being added is when its screen's Cancel is pressed: librclone.RPC gives every
		// call a context nothing ends, and a mistyped address's attempt ran on to its end.
		ctx, cancel := context.WithCancel(r.Context())
		defer cancel()
		if call := r.Header.Get("Spatiand-Call"); call != "" {
			s.calls.Store(call, &running{cancel: cancel, method: method})
			defer s.calls.Delete(call)
		}
		out, status := rpc(ctx, method, input)
		// A remote set up, changed or deleted: what was made of the old list is stale.
		if strings.HasPrefix(method, "config/") && method != "config/listremotes" && method != "config/providers" && method != "config/dump" && method != "config/get" {
			s.vfses.forget()
		}
		w.Header().Set("Content-Type", "application/json")
		w.WriteHeader(status)
		io.WriteString(w, out)
	case strings.HasPrefix(r.URL.Path, "/dav/"):
		w = &scriptless{ResponseWriter: w}
		rest := strings.TrimPrefix(r.URL.Path, "/dav/")
		remote, _, _ := strings.Cut(rest, "/")
		if remote == "" {
			s.listRemotesAsDav(w, r)
			return
		}
		v, err := s.vfses.get(r.Context(), remote)
		if err != nil {
			http.Error(w, err.Error(), http.StatusNotFound)
			return
		}
		handler := &webdav.Handler{Prefix: "/dav/" + remote, FileSystem: davFS{v}, LockSystem: s.locks, Logger: func(r *http.Request, err error) {
			if err != nil && !errors.Is(err, os.ErrNotExist) {
				log.Printf("%s %s: %v", r.Method, r.URL.Path, err)
			}
		}}
		handler.ServeHTTP(w, r)
	default:
		http.NotFound(w, r)
	}
}

// postedJSON says whether a request is a POST of JSON, as every control call of Spatiand's own
// programs is.
// rpc is librclone.RPC with the call's own context, which librclone gives none: the same parsing,
// the same job, the same answer and errors (as rclone's rc server writes them).
func rpc(ctx context.Context, method string, input string) (output string, status int) {
	in := make(rc.Params)
	failed := func(err error, status int) (string, int) {
		var w strings.Builder
		rc.WriteJSON(&w, rc.Params{"error": err.Error(), "input": in, "status": status, "path": method})
		return w.String(), status
	}
	defer func() {
		if r := recover(); r != nil {
			output, status = failed(fmt.Errorf("panic: %v", r), http.StatusInternalServerError)
		}
	}()
	if err := json.NewDecoder(strings.NewReader(input)).Decode(&in); err != nil {
		return failed(fmt.Errorf("failed to read input JSON: %w", err), http.StatusBadRequest)
	}
	call := rc.Calls.Get(method)
	if call == nil {
		return failed(fmt.Errorf("couldn't find method %q", method), http.StatusNotFound)
	}
	if call.NeedsRequest || call.NeedsResponse {
		return failed(fmt.Errorf("method %q needs the request or the response, not supported", method), http.StatusNotFound)
	}
	_, out, err := jobs.NewJob(ctx, call.Fn, in)
	if err != nil {
		return failed(err, http.StatusInternalServerError)
	}
	if out == nil {
		out = make(rc.Params)
	}
	var w strings.Builder
	if err := rc.WriteJSON(&w, out); err != nil {
		return failed(err, http.StatusInternalServerError)
	}
	return w.String(), http.StatusOK
}

// callOffSignIn ends a sign-in through the browser that a config/create is waiting for: rclone
// waits for its own local page to be visited by the provider's redirect, on nothing else -- not
// the call's context -- so it is visited as a provider visits it when the user refuses
// ("error=access_denied"), and the call ends with that. A workaround: rclone's sign-in has no
// way to be stopped from outside; the proper one is for it to watch the context (rclone's
// lib/oauthutil). Nothing listens there when no sign-in is waiting, and nothing is changed.
func callOffSignIn() {
	client := http.Client{Timeout: 2 * time.Second}
	if response, err := client.Get("http://127.0.0.1:53682/?error=access_denied&error_description=called+off"); err == nil {
		response.Body.Close()
	}
}

func postedJSON(r *http.Request) bool {
	kind, _, _ := strings.Cut(r.Header.Get("Content-Type"), ";")
	return r.Method == http.MethodPost && strings.EqualFold(strings.TrimSpace(kind), "application/json")
}

// scriptless is the network folder's answer as a browser must take it. A page kept on a remote
// -- or an SVG, or XML -- opened in a browser by its address here, which carries this service's
// password, was this service's own: its script could make the control calls (/rc/) and read
// every remote's settings, or copy anything anywhere in the home folder. Now every answer comes
// sandboxed -- no script, and an origin of its own, not this service's -- but a PDF's, and
// nothing is taken for what it is not: a browser is told not to guess a file's kind. Every
// answer, not a list of the kinds a browser runs script in: such a list missed Atom and RSS
// feeds, XML documents a browser runs XHTML script in, and the next kind would be missed too.
// A picture, a film, a sound or text shows in a sandbox as it does outside one.
// Nothing changes for what reads files and runs nothing: FFmpeg, Spatiand's applications, a
// native file manager.
type scriptless struct {
	http.ResponseWriter
	marked bool
}

func (s *scriptless) WriteHeader(code int) {
	s.mark()
	s.ResponseWriter.WriteHeader(code)
}

func (s *scriptless) Write(b []byte) (int, error) {
	s.mark()
	return s.ResponseWriter.Write(b)
}

func (s *scriptless) mark() {
	if s.marked {
		return
	}
	s.marked = true
	h := s.Header()
	h.Set("X-Content-Type-Options", "nosniff")
	if !isPDF(h.Get("Content-Type")) {
		h.Set("Content-Security-Policy", "sandbox")
	}
}

// isPDF says whether an answer is a PDF, left to the browser's own viewer, which a sandbox
// would stop. A browser runs no script of a PDF's in the page's origin.
func isPDF(contentType string) bool {
	kind, _, _ := strings.Cut(contentType, ";")
	return strings.EqualFold(strings.TrimSpace(kind), "application/pdf")
}

// The top of the network folder: each remote, as a folder.
func (s *service) listRemotesAsDav(w http.ResponseWriter, r *http.Request) {
	names := config.FileSections()
	sort.Strings(names)
	if r.Method == "PROPFIND" {
		w.Header().Set("Content-Type", "application/xml; charset=utf-8")
		w.WriteHeader(http.StatusMultiStatus)
		var b strings.Builder
		b.WriteString(`<?xml version="1.0" encoding="utf-8"?><D:multistatus xmlns:D="DAV:">`)
		entry := func(href, name string) {
			fmt.Fprintf(&b, `<D:response><D:href>%s</D:href><D:propstat><D:prop><D:displayname>%s</D:displayname><D:resourcetype><D:collection/></D:resourcetype></D:prop><D:status>HTTP/1.1 200 OK</D:status></D:propstat></D:response>`, href, name)
		}
		entry("/dav/", "Spatiand")
		if r.Header.Get("Depth") != "0" {
			for _, name := range names {
				entry("/dav/"+name+"/", name)
			}
		}
		b.WriteString(`</D:multistatus>`)
		io.WriteString(w, b.String())
		return
	}
	if r.Method == "OPTIONS" {
		w.Header().Set("DAV", "1, 2")
		w.Header().Set("Allow", "OPTIONS, PROPFIND, GET")
		return
	}
	w.Header().Set("Content-Type", "text/html; charset=utf-8")
	io.WriteString(w, "<!doctype html><title>Spatiand storage</title><h1>Remotes</h1><ul>")
	for _, name := range names {
		fmt.Fprintf(w, `<li><a href="/dav/%s/">%s</a></li>`, name, name)
	}
	io.WriteString(w, "</ul>")
}

func main() {
	file, err := runtimeFile()
	if err != nil {
		log.Fatalf("nowhere to say where this service is: %v", err)
	}
	started := turn(file, 10*time.Second)
	if alreadyRunning(file) {
		fmt.Println("spatiand-storage is already running")
		return
	}
	if err := os.MkdirAll(filepath.Dir(configPath()), 0o700); err != nil {
		log.Fatalf("no place for the remotes: %v", err)
	}
	// rclone's config is ours, not the user's own rclone's: their remotes are copied in only
	// when they ask (/import).
	if err := config.SetConfigPath(configPath()); err != nil {
		log.Fatalf("the remotes' file: %v", err)
	}
	librclone.Initialize()

	// The same token from one start to the next, so that a network folder a native file
	// manager has remembered goes on opening.
	tokenFile := tokenPath()
	token := ""
	if kept, err := os.ReadFile(tokenFile); err == nil && len(strings.TrimSpace(string(kept))) >= 16 {
		token = strings.TrimSpace(string(kept))
	} else {
		raw := make([]byte, 16)
		if _, err := rand.Read(raw); err != nil {
			log.Fatalf("no token: %v", err)
		}
		token = hex.EncodeToString(raw)
		os.WriteFile(tokenFile, []byte(token+"\n"), 0o600)
	}
	listener, err := net.Listen("tcp", fmt.Sprintf("127.0.0.1:%d", preferredPort))
	if err != nil {
		listener, err = net.Listen("tcp", "127.0.0.1:0")
		if err != nil {
			log.Fatalf("nowhere to listen: %v", err)
		}
	}
	port := listener.Addr().(*net.TCPAddr).Port
	program, stamp := programStamp()
	where := place{Port: port, Token: token, Pid: os.Getpid(), Dav: fmt.Sprintf("http://spatiand:%s@127.0.0.1:%d/dav/", token, port), Program: program, Stamp: stamp}
	encoded, _ := json.Marshal(where)
	if err := os.WriteFile(file+".new", encoded, 0o600); err == nil {
		os.Rename(file+".new", file)
	}
	// Whoever waited for its turn finds this one: it is listened for already.
	started()
	defer os.Remove(file)
	log.Printf("spatiand-storage on 127.0.0.1:%d, remotes in %s", port, configPath())
	s := &service{token: token, vfses: vfses{byRemote: map[string]*vfs.VFS{}}, locks: webdav.NewMemLS()}
	server := &http.Server{Handler: s, ReadHeaderTimeout: 10 * time.Second}
	if err := server.Serve(listener); err != nil {
		log.Fatal(err)
	}
}
