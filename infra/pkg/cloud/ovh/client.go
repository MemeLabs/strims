// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package ovh

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net/http"
	"strconv"
	"strings"
	"time"

	"github.com/MemeLabs/strims/infra/pkg/cloud"
	"golang.org/x/oauth2"
	"golang.org/x/oauth2/clientcredentials"
)

type endpoint struct {
	api, token, subsidiary string
}

// endpoints are the API endpoints; ovh-ca also serves the USD-billed world
// subsidiary (WE), and CAD-billed accounts there set subsidiary CA.
var endpoints = map[string]endpoint{
	"ovh-us": {"https://api.us.ovhcloud.com/1.0", "https://auth.us.ovhcloud.com/oauth2/token", "US"},
	"ovh-ca": {"https://api.ca.ovhcloud.com/1.0", "https://auth.ca.ovhcloud.com/oauth2/token", "WE"},
	"ovh-eu": {"https://api.eu.ovhcloud.com/1.0", "https://auth.eu.ovhcloud.com/oauth2/token", "FR"},
}

// client is an account's API: public calls go through public, the rest
// through authed with the account's OAuth2 client credentials.
type client struct {
	endpoint endpoint
	public   *http.Client
	authed   *http.Client
	now      func() time.Time
}

// newClient returns the client of an account at an endpoint; subsidiary
// empty is the endpoint's. API calls and token requests go through base;
// nil is http.DefaultClient.
func newClient(name, id, secret, subsidiary string, base *http.Client) (client, error) {
	ep, ok := endpoints[name]
	if !ok {
		return client{}, fmt.Errorf("unknown endpoint %q", name)
	}
	if id == "" || secret == "" {
		return client{}, errors.New("client_id and client_secret are required")
	}
	if subsidiary != "" {
		ep.subsidiary = subsidiary
	}
	if base == nil {
		base = http.DefaultClient
	}
	cc := clientcredentials.Config{
		ClientID:     id,
		ClientSecret: secret,
		TokenURL:     ep.token,
		Scopes:       []string{"all"},
	}
	ts := cc.TokenSource(context.WithValue(context.Background(), oauth2.HTTPClient, base))
	return client{
		endpoint: ep,
		public:   base,
		authed:   &http.Client{Transport: &oauth2.Transport{Source: ts, Base: base.Transport}, Timeout: base.Timeout},
		now:      time.Now,
	}, nil
}

// apiError is an error response from the API.
type apiError struct {
	Status     int
	Class      string `json:"class"`
	Message    string `json:"message"`
	RetryAfter time.Duration
}

func (e *apiError) Error() string {
	return fmt.Sprintf("ovh: %d %s: %s", e.Status, e.Class, e.Message)
}

func (c *client) call(ctx context.Context, method, path string, in, out any) error {
	return c.do(ctx, c.authed, method, path, in, out)
}

func (c *client) do(ctx context.Context, hc *http.Client, method, path string, in, out any) error {
	var body io.Reader
	if in != nil {
		b, err := json.Marshal(in)
		if err != nil {
			return err
		}
		body = bytes.NewReader(b)
	}
	req, err := http.NewRequestWithContext(ctx, method, c.endpoint.api+path, body)
	if err != nil {
		return err
	}
	req.Header.Set("Accept", "application/json")
	if in != nil {
		req.Header.Set("Content-Type", "application/json")
	}
	res, err := hc.Do(req)
	if err != nil {
		return err
	}
	defer res.Body.Close()
	b, err := io.ReadAll(res.Body)
	if err != nil {
		return err
	}
	if res.StatusCode < 200 || res.StatusCode > 299 {
		e := &apiError{Status: res.StatusCode}
		json.Unmarshal(b, e)
		if s, err := strconv.Atoi(res.Header.Get("Retry-After")); err == nil {
			e.RetryAfter = time.Duration(s) * time.Second
		}
		return wrap(e)
	}
	if out == nil || len(bytes.TrimSpace(b)) == 0 {
		return nil
	}
	return json.Unmarshal(b, out)
}

func wrap(err error) error {
	var e *apiError
	if !errors.As(err, &e) {
		return err
	}
	msg := strings.ToLower(e.Message)
	switch {
	case e.Status == http.StatusNotFound:
		return fmt.Errorf("%w: %w", cloud.ErrNotFound, err)
	case e.Status == http.StatusTooManyRequests:
		return &cloud.RateLimitError{RetryAfter: max(e.RetryAfter, time.Second), Err: err}
	case strings.Contains(msg, "quota"):
		return fmt.Errorf("%w: %w", cloud.ErrQuota, err)
	case strings.Contains(msg, "not available") || strings.Contains(msg, "no valid host"):
		return fmt.Errorf("%w: %w", cloud.ErrSoldOut, err)
	case e.Status == http.StatusConflict:
		return fmt.Errorf("%w: %w", cloud.ErrExists, err)
	}
	return err
}

// keyID is an authorized key's type and data.
func keyID(authorized string) string {
	f := strings.Fields(authorized)
	if len(f) < 2 {
		return authorized
	}
	return f[0] + " " + f[1]
}
