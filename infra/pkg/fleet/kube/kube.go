// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

// Package kube reads the relays' nodes from the fleet's cluster.
package kube

import (
	"context"
	"fmt"
	"net/netip"

	corev1 "k8s.io/api/core/v1"
	apierrors "k8s.io/apimachinery/pkg/api/errors"
	metav1 "k8s.io/apimachinery/pkg/apis/meta/v1"
	"k8s.io/apimachinery/pkg/labels"
	"k8s.io/client-go/kubernetes"
	"k8s.io/client-go/rest"
	"k8s.io/client-go/tools/clientcmd"
)

const (
	// RelaySelector selects the relays' nodes.
	RelaySelector = "strims.gg/role=relay"
	// Namespace holds the relay pods.
	Namespace = "strims"
	// PodSelector selects the relay pods.
	PodSelector = "app=relay"
)

var relays = func() labels.Selector {
	s, err := labels.Parse(RelaySelector)
	if err != nil {
		panic(err)
	}
	return s
}()

// Node is a relay's cluster node.
type Node struct {
	Name string
	// ExternalIPs are the node's public addresses.
	ExternalIPs []netip.Addr
	// API is the address the relay's API listens on: the network address
	// of the node's IPv4 pod CIDR, which flannel gives its flannel-wg
	// interface. Invalid while the node has none.
	API netip.Addr
	// Ready is whether the relay pod on the node is ready.
	Ready bool
}

// Cluster is the fleet's cluster.
type Cluster struct {
	client kubernetes.Interface
}

// New is the cluster client talks to.
func New(client kubernetes.Interface) *Cluster {
	return &Cluster{client: client}
}

// Open is the cluster a kubeconfig file names, or with "" the one this
// process runs in.
func Open(kubeconfig string) (*Cluster, error) {
	var cfg *rest.Config
	var err error
	if kubeconfig == "" {
		cfg, err = rest.InClusterConfig()
	} else {
		cfg, err = clientcmd.BuildConfigFromFlags("", kubeconfig)
	}
	if err != nil {
		return nil, fmt.Errorf("kube: %w", err)
	}
	client, err := kubernetes.NewForConfig(cfg)
	if err != nil {
		return nil, fmt.Errorf("kube: %w", err)
	}
	return New(client), nil
}

// Nodes are the relays' nodes, by name.
func (c *Cluster) Nodes(ctx context.Context) ([]Node, error) {
	nodes, err := c.client.CoreV1().Nodes().List(ctx, metav1.ListOptions{LabelSelector: RelaySelector})
	if err != nil {
		return nil, fmt.Errorf("kube: listing nodes: %w", err)
	}
	pods, err := c.client.CoreV1().Pods(Namespace).List(ctx, metav1.ListOptions{LabelSelector: PodSelector})
	if err != nil {
		return nil, fmt.Errorf("kube: listing relay pods: %w", err)
	}
	ready := map[string]bool{}
	for _, p := range pods.Items {
		if p.DeletionTimestamp == nil && podReady(&p) {
			ready[p.Spec.NodeName] = true
		}
	}
	out := make([]Node, 0, len(nodes.Items))
	for _, n := range nodes.Items {
		node := Node{Name: n.Name, Ready: ready[n.Name]}
		for _, a := range n.Status.Addresses {
			if ip, err := netip.ParseAddr(a.Address); a.Type == corev1.NodeExternalIP && err == nil {
				node.ExternalIPs = append(node.ExternalIPs, ip)
			}
		}
		cidrs := n.Spec.PodCIDRs
		if len(cidrs) == 0 && n.Spec.PodCIDR != "" {
			cidrs = []string{n.Spec.PodCIDR}
		}
		for _, s := range cidrs {
			if p, err := netip.ParsePrefix(s); err == nil && p.Addr().Is4() {
				node.API = p.Masked().Addr()
				break
			}
		}
		out = append(out, node)
	}
	return out, nil
}

func podReady(p *corev1.Pod) bool {
	for _, c := range p.Status.Conditions {
		if c.Type == corev1.PodReady {
			return c.Status == corev1.ConditionTrue
		}
	}
	return false
}

// DeleteNode deletes the relay node named name; one already gone is
// deleted, and one that isn't a relay's is refused.
func (c *Cluster) DeleteNode(ctx context.Context, name string) error {
	nodes := c.client.CoreV1().Nodes()
	n, err := nodes.Get(ctx, name, metav1.GetOptions{})
	switch {
	case apierrors.IsNotFound(err):
		return nil
	case err != nil:
		return fmt.Errorf("kube: node %s: %w", name, err)
	case !relays.Matches(labels.Set(n.Labels)):
		return fmt.Errorf("kube: node %s isn't a relay's", name)
	}
	err = nodes.Delete(ctx, name, metav1.DeleteOptions{Preconditions: metav1.NewUIDPreconditions(string(n.UID))})
	if err != nil && !apierrors.IsNotFound(err) {
		return fmt.Errorf("kube: deleting node %s: %w", name, err)
	}
	return nil
}
