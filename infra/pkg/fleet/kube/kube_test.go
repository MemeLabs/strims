// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package kube_test

import (
	"context"
	"net/netip"
	"slices"
	"testing"

	corev1 "k8s.io/api/core/v1"
	metav1 "k8s.io/apimachinery/pkg/apis/meta/v1"
	"k8s.io/apimachinery/pkg/types"
	"k8s.io/client-go/kubernetes/fake"

	"github.com/MemeLabs/strims/infra/pkg/fleet/kube"
)

func node(name string, labels map[string]string, cidrs []string, addrs ...corev1.NodeAddress) *corev1.Node {
	return &corev1.Node{
		ObjectMeta: metav1.ObjectMeta{Name: name, UID: types.UID("uid-" + name), Labels: labels},
		Spec:       corev1.NodeSpec{PodCIDRs: cidrs},
		Status:     corev1.NodeStatus{Addresses: addrs},
	}
}

func pod(name, node string, ready bool) *corev1.Pod {
	status := corev1.ConditionFalse
	if ready {
		status = corev1.ConditionTrue
	}
	return &corev1.Pod{
		ObjectMeta: metav1.ObjectMeta{Name: name, Namespace: kube.Namespace, Labels: map[string]string{"app": "relay"}},
		Spec:       corev1.PodSpec{NodeName: node},
		Status:     corev1.PodStatus{Conditions: []corev1.PodCondition{{Type: corev1.PodReady, Status: status}}},
	}
}

func TestNodes(t *testing.T) {
	relay := map[string]string{"strims.gg/role": "relay"}
	client := fake.NewClientset(
		node("a", relay, []string{"10.42.3.0/24", "fd42:42:0:3::/64"},
			corev1.NodeAddress{Type: corev1.NodeInternalIP, Address: "203.0.113.5"},
			corev1.NodeAddress{Type: corev1.NodeExternalIP, Address: "203.0.113.5"},
			corev1.NodeAddress{Type: corev1.NodeExternalIP, Address: "2001:db8::5"},
			corev1.NodeAddress{Type: corev1.NodeHostName, Address: "a"}),
		node("b", relay, nil),
		node("core", map[string]string{"strims.gg/role": "core"}, []string{"10.42.0.0/24"}),
		pod("relay-1", "a", true),
		pod("relay-2", "b", false),
	)
	c := kube.New(client)
	ctx := context.Background()
	got, err := c.Nodes(ctx)
	if err != nil {
		t.Fatal(err)
	}
	if len(got) != 2 {
		t.Fatalf("nodes %+v", got)
	}
	a, b := got[0], got[1]
	if a.Name != "a" || !a.Ready || a.API != netip.MustParseAddr("10.42.3.0") ||
		!slices.Equal(a.ExternalIPs, []netip.Addr{netip.MustParseAddr("203.0.113.5"), netip.MustParseAddr("2001:db8::5")}) {
		t.Errorf("a %+v", a)
	}
	if b.Name != "b" || b.Ready || b.API.IsValid() || len(b.ExternalIPs) != 0 {
		t.Errorf("b %+v", b)
	}
	if err := c.DeleteNode(ctx, "core"); err == nil {
		t.Error("deleted the core's node")
	}
	if err := c.DeleteNode(ctx, "a"); err != nil {
		t.Fatal(err)
	}
	if err := c.DeleteNode(ctx, "a"); err != nil {
		t.Errorf("deleting a gone node: %v", err)
	}
	if got, _ := c.Nodes(ctx); len(got) != 1 || got[0].Name != "b" {
		t.Errorf("after the delete %+v", got)
	}
	if _, err := client.CoreV1().Nodes().Get(ctx, "core", metav1.GetOptions{}); err != nil {
		t.Errorf("the core's node: %v", err)
	}
}
