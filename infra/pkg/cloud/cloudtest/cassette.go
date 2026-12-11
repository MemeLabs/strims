// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package cloudtest

import (
	"bytes"
	"encoding/json"
	"fmt"
	"io"
	"maps"
	"net/http"
	"net/netip"
	"net/url"
	"os"
	"regexp"
	"slices"
	"strings"
	"sync"
	"testing"
)

// Interaction is one recorded HTTP exchange. Bodies that aren't JSON are
// kept as JSON strings.
type Interaction struct {
	Method   string            `json:"method"`
	URL      string            `json:"url"`
	Request  json.RawMessage   `json:"request,omitempty"`
	Status   int               `json:"status"`
	Header   map[string]string `json:"header,omitempty"`
	Response json.RawMessage   `json:"response,omitempty"`
}

var keptHeaders = []string{"Content-Type", "Retry-After"}

// Player serves a cassette: a request gets the next unplayed interaction
// with its method and URL, or the last one once all have played.
type Player struct {
	t    testing.TB
	mu   sync.Mutex
	tape []Interaction
	used []bool
	// Requests are the requests served, bodies included.
	Requests []Interaction
}

// Replay loads the cassette at path.
func Replay(t testing.TB, path string) *Player {
	b, err := os.ReadFile(path)
	if err != nil {
		t.Fatalf("cassette: %v", err)
	}
	var tape []Interaction
	if err := json.Unmarshal(b, &tape); err != nil {
		t.Fatalf("cassette %s: %v", path, err)
	}
	return &Player{t: t, tape: tape, used: make([]bool, len(tape))}
}

// Client is an HTTP client served by the player.
func (p *Player) Client() *http.Client { return &http.Client{Transport: p} }

func (p *Player) RoundTrip(r *http.Request) (*http.Response, error) {
	body, err := readBody(r.Body)
	if err != nil {
		return nil, err
	}
	p.mu.Lock()
	defer p.mu.Unlock()
	p.Requests = append(p.Requests, Interaction{Method: r.Method, URL: r.URL.String(), Request: jsonOf(body)})
	last := -1
	for i, in := range p.tape {
		if in.Method != r.Method || in.URL != r.URL.String() {
			continue
		}
		last = i
		if !p.used[i] {
			p.used[i] = true
			return response(r, in), nil
		}
	}
	if last < 0 {
		p.t.Errorf("cassette: no interaction for %s %s", r.Method, r.URL)
		return nil, fmt.Errorf("cassette: no interaction for %s %s", r.Method, r.URL)
	}
	return response(r, p.tape[last]), nil
}

func response(r *http.Request, in Interaction) *http.Response {
	h := http.Header{}
	for k, v := range in.Header {
		h.Set(k, v)
	}
	var body []byte
	var s string
	if len(in.Response) > 0 && json.Unmarshal(in.Response, &s) == nil && !strings.HasPrefix(h.Get("Content-Type"), "application/json") {
		body = []byte(s)
	} else {
		body = jsonOf(in.Response)
	}
	return &http.Response{
		Status:        http.StatusText(in.Status),
		StatusCode:    in.Status,
		Proto:         "HTTP/1.1",
		ProtoMajor:    1,
		ProtoMinor:    1,
		Header:        h,
		Body:          io.NopCloser(bytes.NewReader(body)),
		ContentLength: int64(len(body)),
		Request:       r,
	}
}

// Recorder passes requests to the network and keeps the exchanges, but
// not one that repeats the last kept for its method and URL.
type Recorder struct {
	mu    sync.Mutex
	tape  []Interaction
	scrub *Scrubber
	next  http.RoundTripper
}

// Record returns a recorder that writes its cassette to path when t ends.
// Each interaction passes through scrub before it is kept.
func Record(t testing.TB, path string, scrub *Scrubber) *Recorder {
	r := &Recorder{scrub: scrub, next: http.DefaultTransport}
	t.Cleanup(func() {
		r.mu.Lock()
		defer r.mu.Unlock()
		b, err := json.MarshalIndent(r.tape, "", "  ")
		if err != nil {
			t.Errorf("cassette: %v", err)
			return
		}
		if err := os.WriteFile(path, append(b, '\n'), 0o644); err != nil {
			t.Errorf("cassette: %v", err)
		}
	})
	return r
}

// Client is an HTTP client through the recorder.
func (rec *Recorder) Client() *http.Client { return &http.Client{Transport: rec} }

func (rec *Recorder) RoundTrip(r *http.Request) (*http.Response, error) {
	body, err := readBody(r.Body)
	if err != nil {
		return nil, err
	}
	r = r.Clone(r.Context())
	r.Body = io.NopCloser(bytes.NewReader(body))
	res, err := rec.next.RoundTrip(r)
	if err != nil {
		return nil, err
	}
	resBody, err := readBody(res.Body)
	if err != nil {
		return nil, err
	}
	res.Body = io.NopCloser(bytes.NewReader(resBody))
	in := Interaction{
		Method:   r.Method,
		URL:      r.URL.String(),
		Request:  jsonOf(body),
		Status:   res.StatusCode,
		Header:   map[string]string{},
		Response: jsonOf(resBody),
	}
	for _, k := range keptHeaders {
		if v := res.Header.Get(k); v != "" {
			in.Header[k] = v
		}
	}
	rec.mu.Lock()
	defer rec.mu.Unlock()
	rec.scrub.Scrub(&in)
	for i := len(rec.tape) - 1; i >= 0; i-- {
		if l := rec.tape[i]; l.Method == in.Method && l.URL == in.URL {
			if l.Status == in.Status && bytes.Equal(l.Response, in.Response) && maps.Equal(l.Header, in.Header) {
				return res, nil
			}
			break
		}
	}
	rec.tape = append(rec.tape, in)
	return res, nil
}

func readBody(b io.ReadCloser) ([]byte, error) {
	if b == nil {
		return nil, nil
	}
	defer b.Close()
	return io.ReadAll(b)
}

func jsonOf(b []byte) json.RawMessage {
	if len(bytes.TrimSpace(b)) == 0 {
		return nil
	}
	if json.Valid(b) {
		var buf bytes.Buffer
		if json.Compact(&buf, b) == nil {
			return buf.Bytes()
		}
	}
	s, _ := json.Marshal(string(b))
	return s
}

// Scrubber replaces public addresses and secret fields in recordings, the
// same value always with the same replacement.
type Scrubber struct {
	// Keys are JSON object keys whose string and number values are replaced,
	// unless the value is one of Keep.
	Keys []string
	Keep []string
	// Replace maps exact strings, such as credentials and account IDs, to
	// their stand-ins everywhere in an interaction.
	Replace map[string]string
	// Bodies rewrite the response of each URL that matches.
	Bodies map[*regexp.Regexp]func(json.RawMessage) json.RawMessage
	ips    map[netip.Addr]netip.Addr
}

var (
	scrubbed4   = netip.MustParsePrefix("203.0.113.0/24")
	ipv4Pattern = regexp.MustCompile(`\b(?:\d{1,3}\.){3}\d{1,3}\b`)
	ipv6Pattern = regexp.MustCompile(`[0-9A-Fa-f]{1,4}(?::[0-9A-Fa-f]{0,4}){2,7}`)
)

// Scrub rewrites in.
func (s *Scrubber) Scrub(in *Interaction) {
	for _, k := range slices.Sorted(maps.Keys(s.Replace)) {
		v := s.Replace[k]
		in.URL = strings.ReplaceAll(in.URL, k, v)
		in.Request = replaceJSON(in.Request, k, v)
		in.Response = replaceJSON(in.Response, k, v)
	}
	in.URL = s.ipText(in.URL)
	for re, f := range s.Bodies {
		if re.MatchString(in.URL) && len(in.Response) > 0 {
			in.Response = f(in.Response)
		}
	}
	in.Request = s.body(in.Request)
	in.Response = s.body(in.Response)
}

// replaceJSON replaces old in b's text, in its JSON-escaped form and in its
// query-escaped form.
func replaceJSON(b json.RawMessage, old, new string) json.RawMessage {
	if len(b) == 0 || old == "" {
		return b
	}
	b = bytes.ReplaceAll(b, []byte(old), []byte(new))
	eo, _ := json.Marshal(old)
	en, _ := json.Marshal(new)
	b = bytes.ReplaceAll(b, eo[1:len(eo)-1], en[1:len(en)-1])
	return bytes.ReplaceAll(b, []byte(url.QueryEscape(old)), []byte(url.QueryEscape(new)))
}

func (s *Scrubber) body(b json.RawMessage) json.RawMessage {
	if len(b) == 0 {
		return b
	}
	var v any
	d := json.NewDecoder(bytes.NewReader(b))
	d.UseNumber()
	if d.Decode(&v) != nil {
		return b
	}
	v = s.walk(v, false)
	out, err := json.Marshal(v)
	if err != nil {
		return b
	}
	return out
}

func (s *Scrubber) walk(v any, secret bool) any {
	switch v := v.(type) {
	case map[string]any:
		for _, k := range slices.Sorted(maps.Keys(v)) {
			v[k] = s.walk(v[k], secret || s.isKey(k))
		}
		return v
	case []any:
		for i, x := range v {
			v[i] = s.walk(x, secret)
		}
		return v
	case string:
		if secret && !slices.Contains(s.Keep, v) {
			return "scrubbed"
		}
		return s.ipText(v)
	case json.Number:
		if secret {
			return json.Number("0")
		}
		return v
	}
	return v
}

func (s *Scrubber) isKey(k string) bool {
	return slices.Contains(s.Keys, k)
}

func (s *Scrubber) ipText(t string) string {
	t = ipv4Pattern.ReplaceAllStringFunc(t, s.ip)
	return ipv6Pattern.ReplaceAllStringFunc(t, s.ip)
}

func (s *Scrubber) ip(t string) string {
	a, err := netip.ParseAddr(t)
	if err != nil || !public(a) {
		return t
	}
	if s.ips == nil {
		s.ips = map[netip.Addr]netip.Addr{}
	}
	r, ok := s.ips[a]
	if !ok {
		n := len(s.ips) + 1
		if a.Is4() {
			r = netip.AddrFrom4([4]byte{203, 0, 113, byte(n)})
		} else {
			r = netip.AddrFrom16([16]byte{0x20, 0x01, 0x0d, 0xb8, 6: byte(n >> 8), 7: byte(n)})
		}
		s.ips[a] = r
	}
	return r.String()
}

func public(a netip.Addr) bool {
	if a.Is4() {
		return a.IsGlobalUnicast() && !a.IsPrivate() && !scrubbed4.Contains(a)
	}
	b := a.As16()
	return b[0]&0xe0 == 0x20 && !(b[0] == 0x20 && b[1] == 0x01 && b[2] == 0x0d && b[3] == 0xb8)
}
