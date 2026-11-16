package listings

import "testing"

func TestParseBoundingBoxAcceptsAWellFormedBox(t *testing.T) {
	box, ok, err := ParseBoundingBox("-112.2,33.2,-111.6,33.7")
	if err != nil || !ok {
		t.Fatalf("ok=%v err=%v", ok, err)
	}
	if box.West != -112.2 || box.North != 33.7 {
		t.Fatalf("box = %+v", box)
	}
}

func TestParseBoundingBoxIsOptional(t *testing.T) {
	if _, ok, err := ParseBoundingBox(""); ok || err != nil {
		t.Fatalf("empty bbox: ok=%v err=%v", ok, err)
	}
}

func TestParseBoundingBoxRejectsBadInput(t *testing.T) {
	for _, raw := range []string{"1,2,3", "a,b,c,d", "-111,33,-112,34", "-112,34,-111,33", "-190,33,-111,34", "-112,33,-111,91"} {
		if _, _, err := ParseBoundingBox(raw); err == nil {
			t.Fatalf("%q should be rejected", raw)
		}
	}
}

func TestFilterByBoxKeepsOnlyHomesInside(t *testing.T) {
	box := BoundingBox{West: -112, South: 33, East: -111, North: 34}
	items := []Listing{
		{Latitude: 33.5, Longitude: -111.5},
		{Latitude: 35.0, Longitude: -111.5},
		{Latitude: 33.5, Longitude: -110.0},
	}
	if got := FilterByBox(items, box); len(got) != 1 || got[0].Latitude != 33.5 || got[0].Longitude != -111.5 {
		t.Fatalf("inside = %+v", got)
	}
}
