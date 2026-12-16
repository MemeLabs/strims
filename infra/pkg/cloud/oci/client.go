// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package oci

import (
	"context"
	"crypto"
	"crypto/rsa"
	"crypto/sha256"
	"crypto/x509"
	"encoding/base64"
	"encoding/json"
	"encoding/pem"
	"errors"
	"fmt"
	"io"
	"net/http"
	"net/url"
	"strconv"
	"strings"
	"time"

	"github.com/MemeLabs/strims/infra/pkg/cloud"
)

// parseKey reads an API key's PEM, PKCS#1 or PKCS#8.
func parseKey(p string) (*rsa.PrivateKey, error) {
	b, _ := pem.Decode([]byte(p))
	if b == nil {
		return nil, errors.New("private_key holds no PEM block")
	}
	switch b.Type {
	case "RSA PRIVATE KEY":
		return x509.ParsePKCS1PrivateKey(b.Bytes)
	case "PRIVATE KEY":
		k, err := x509.ParsePKCS8PrivateKey(b.Bytes)
		if err != nil {
			return nil, err
		}
		rk, ok := k.(*rsa.PrivateKey)
		if !ok {
			return nil, fmt.Errorf("private_key is a %T, not RSA", k)
		}
		return rk, nil
	}
	return nil, fmt.Errorf("private_key is a %q block", b.Type)
}

// signingString is what Oracle's request signature signs for a request
// without a body.
func signingString(method string, u *url.URL, date string) string {
	return "date: " + date + "\n(request-target): " + strings.ToLower(method) + " " + u.RequestURI() + "\nhost: " + u.Host
}

// sign signs a request without a body with the account's API key.
func (p *Provider) sign(r *http.Request) error {
	date := p.now().UTC().Format(http.TimeFormat)
	r.Header.Set("Date", date)
	h := sha256.Sum256([]byte(signingString(r.Method, r.URL, date)))
	sig, err := rsa.SignPKCS1v15(nil, p.key, crypto.SHA256, h[:])
	if err != nil {
		return err
	}
	r.Header.Set("Authorization", fmt.Sprintf(`Signature version="1",keyId="%s/%s/%s",algorithm="rsa-sha256",headers="date (request-target) host",signature="%s"`,
		p.c.Tenancy, p.c.User, p.c.Fingerprint, base64.StdEncoding.EncodeToString(sig)))
	return nil
}

// query encodes q with spaces as %20, as the API signs them.
func query(kv ...string) string {
	q := url.Values{}
	for i := 0; i+1 < len(kv); i += 2 {
		q.Set(kv[i], kv[i+1])
	}
	return strings.ReplaceAll(q.Encode(), "+", "%20")
}

// apiError is an error response from the API.
type apiError struct {
	Status     int
	Code       string `json:"code"`
	Message    string `json:"message"`
	RetryAfter time.Duration
}

func (e *apiError) Error() string {
	return fmt.Sprintf("oci: %d %s: %s", e.Status, e.Code, e.Message)
}

// get decodes the JSON at u into out, signed when signed, and returns the
// next page's token.
func (p *Provider) get(ctx context.Context, u string, signed bool, out any) (string, error) {
	req, err := http.NewRequestWithContext(ctx, http.MethodGet, u, nil)
	if err != nil {
		return "", err
	}
	req.Header.Set("Accept", "application/json")
	if signed {
		if err := p.sign(req); err != nil {
			return "", err
		}
	}
	res, err := p.hc.Do(req)
	if err != nil {
		return "", err
	}
	defer res.Body.Close()
	b, err := io.ReadAll(res.Body)
	if err != nil {
		return "", err
	}
	if res.StatusCode < 200 || res.StatusCode > 299 {
		e := &apiError{Status: res.StatusCode}
		json.Unmarshal(b, e)
		if s, err := strconv.Atoi(res.Header.Get("Retry-After")); err == nil {
			e.RetryAfter = time.Duration(s) * time.Second
		}
		switch e.Status {
		case http.StatusNotFound:
			return "", fmt.Errorf("%w: %w", cloud.ErrNotFound, e)
		case http.StatusTooManyRequests:
			return "", &cloud.RateLimitError{RetryAfter: max(e.RetryAfter, time.Second), Err: e}
		}
		return "", e
	}
	if err := json.Unmarshal(b, out); err != nil {
		return "", fmt.Errorf("oci: %s: %w", u, err)
	}
	return res.Header.Get("Opc-Next-Page"), nil
}

// list gets every page of the signed list at base with query q.
func list[T any](ctx context.Context, p *Provider, base string, q ...string) ([]T, error) {
	var all []T
	page := ""
	for {
		kv := q
		if page != "" {
			kv = append(append([]string(nil), q...), "page", page)
		}
		var out []T
		next, err := p.get(ctx, base+"?"+query(kv...), true, &out)
		if err != nil {
			return nil, err
		}
		all = append(all, out...)
		if next == "" {
			return all, nil
		}
		page = next
	}
}
