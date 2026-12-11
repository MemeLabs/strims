// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package cloudtest

import (
	"context"
	"encoding/json"
	"errors"
	"io"
	"net/http"
	"net/http/httptest"
	"path/filepath"
	"regexp"
	"strings"
	"testing"

	"github.com/MemeLabs/strims/infra/pkg/cloud"
)

func TestFakeConforms(t *testing.T) {
	f := NewFake("fake")
	f.AddUnmanaged(cloud.Node{Name: "core", Location: "fra", Plan: "large", State: cloud.StateRunning})
	Lifecycle(t, f, cloud.NodeSpec{Name: "relay-1", Location: "fra", Plan: "small", Labels: map[string]string{"role": "relay"}}, cloud.Poller{})
	Market(t, f)
}

func TestFakeRefusals(t *testing.T) {
	ctx := context.Background()
	f := NewFake("fake")
	f.SoldOut = map[cloud.PlanAt]bool{{Plan: "large", Location: "ewr"}: true}
	f.MaxInstances = 2
	core := f.AddUnmanaged(cloud.Node{Name: "core", Location: "fra", Plan: "large"})

	if _, err := f.Create(ctx, cloud.NodeSpec{Name: "a", Location: "ewr", Plan: "large"}); !errors.Is(err, cloud.ErrSoldOut) {
		t.Errorf("Create sold out = %v", err)
	}
	if _, err := f.Create(ctx, cloud.NodeSpec{Name: "a", Location: "ewr", Plan: "small"}); err != nil {
		t.Fatal(err)
	}
	if _, err := f.Create(ctx, cloud.NodeSpec{Name: "b", Location: "ewr", Plan: "small"}); !errors.Is(err, cloud.ErrQuota) {
		t.Errorf("Create past quota = %v", err)
	}
	if err := f.Delete(ctx, core.ID); !errors.Is(err, cloud.ErrUnmanaged) {
		t.Errorf("Delete unmanaged = %v", err)
	}
	if _, err := f.SetLabels(ctx, core.ID, nil); !errors.Is(err, cloud.ErrUnmanaged) {
		t.Errorf("SetLabels unmanaged = %v", err)
	}
}

func TestCassetteRoundTrip(t *testing.T) {
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		body, _ := io.ReadAll(r.Body)
		w.Header().Set("Content-Type", "application/json")
		w.Header().Set("Retry-After", "3")
		switch r.URL.Path {
		case "/servers":
			w.Write([]byte(`{"servers":[{"ip":"8.8.4.4","v6":"2a01:4f8:1c1e:abcd::/64","token":"hunter2","fp":"2a:4f:08:1c:1e:ab:cd:ef","echo":` + string(body) + `}]}`))
		case "/account":
			w.Write([]byte(`{"email":"x@example.com","balance":-12.5}`))
		case "/text":
			w.Header().Set("Content-Type", "text/plain")
			w.Write([]byte("plain"))
		}
	}))
	defer srv.Close()

	path := filepath.Join(t.TempDir(), "tape.json")
	t.Run("record", func(t *testing.T) {
		rec := Record(t, path, &Scrubber{
			Keys:    []string{"token"},
			Replace: map[string]string{"s3cr/et": "SECRET", "pr0ject": "PROJECT"},
			Bodies: map[*regexp.Regexp]func(json.RawMessage) json.RawMessage{
				regexp.MustCompile(`/account$`): func(json.RawMessage) json.RawMessage { return json.RawMessage(`{"balance":0}`) },
			},
		})
		c := rec.Client()
		if _, err := c.Post(srv.URL+"/servers", "application/json", strings.NewReader(`{"name":"a"}`)); err != nil {
			t.Fatal(err)
		}
		if _, err := c.Post(srv.URL+"/token", "application/x-www-form-urlencoded", strings.NewReader("client_secret=s3cr%2Fet&id=pr0ject")); err != nil {
			t.Fatal(err)
		}
		if _, err := c.Get(srv.URL + "/project/pr0ject?x=s3cr/et"); err != nil {
			t.Fatal(err)
		}
		for _, p := range []string{"/account", "/text"} {
			if _, err := c.Get(srv.URL + p); err != nil {
				t.Fatal(err)
			}
		}
	})

	p := Replay(t, path)
	c := p.Client()
	res, err := c.Post(srv.URL+"/servers", "application/json", strings.NewReader(`{"name":"b"}`))
	if err != nil {
		t.Fatal(err)
	}
	b, _ := io.ReadAll(res.Body)
	want := `{"servers":[{"echo":{"name":"a"},"fp":"2a:4f:08:1c:1e:ab:cd:ef","ip":"203.0.113.1","token":"scrubbed","v6":"2001:db8:0:2::/64"}]}`
	if string(b) != want || res.Header.Get("Retry-After") != "3" {
		t.Errorf("replayed %s %v,\nwant %s", b, res.Header, want)
	}
	if string(p.Requests[0].Request) != `{"name":"b"}` {
		t.Errorf("request log %s", p.Requests[0].Request)
	}
	for range 2 {
		res, _ = c.Get(srv.URL + "/account")
		b, _ = io.ReadAll(res.Body)
		if string(b) != `{"balance":0}` {
			t.Errorf("account %s", b)
		}
	}
	res, _ = c.Get(srv.URL + "/project/PROJECT?x=SECRET")
	b, _ = io.ReadAll(res.Body)
	if string(b) != "null" && len(b) != 0 {
		t.Errorf("project %q", b)
	}
	for _, r := range p.Requests {
		if strings.Contains(string(r.Request), "s3cr") || strings.Contains(r.URL, "pr0ject") {
			t.Errorf("unscrubbed %s %s", r.URL, r.Request)
		}
	}
	res, _ = c.Get(srv.URL + "/text")
	b, _ = io.ReadAll(res.Body)
	if string(b) != "plain" {
		t.Errorf("text %q", b)
	}
}
