// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

// Package snapshots holds recorded market snapshots, named by their date.
package snapshots

import (
	"bytes"
	"embed"
	"io/fs"
	"slices"
	"strings"

	"github.com/MemeLabs/strims/infra/pkg/cloud"
)

//go:embed *.json
var files embed.FS

// Names lists the snapshots, oldest first.
func Names() []string {
	es, _ := fs.ReadDir(files, ".")
	var names []string
	for _, e := range es {
		names = append(names, strings.TrimSuffix(e.Name(), ".json"))
	}
	slices.Sort(names)
	return names
}

// Read returns the snapshot named name.
func Read(name string) (*cloud.Snapshot, error) {
	b, err := files.ReadFile(name + ".json")
	if err != nil {
		return nil, err
	}
	return cloud.ReadSnapshot(bytes.NewReader(b))
}

// Latest returns the newest snapshot.
func Latest() (*cloud.Snapshot, error) {
	names := Names()
	return Read(names[len(names)-1])
}
