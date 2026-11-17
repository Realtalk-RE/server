package migrations

import (
	"fmt"
	"io/fs"
	"regexp"
	"strings"
	"testing"
)

var migrationFile = regexp.MustCompile(`^(\d+)_.+\.sql$`)

func TestMigrationVersionsAreUniqueAndContiguous(t *testing.T) {
	entries, err := fs.ReadDir(Files, ".")
	if err != nil {
		t.Fatal(err)
	}
	seen := map[string]string{}
	count := 0
	for _, entry := range entries {
		if !strings.HasSuffix(entry.Name(), ".sql") {
			continue
		}
		match := migrationFile.FindStringSubmatch(entry.Name())
		if match == nil {
			t.Fatalf("%s is not named NNNNN_name.sql", entry.Name())
		}
		if other, dup := seen[match[1]]; dup {
			t.Fatalf("%s and %s share version %s", other, entry.Name(), match[1])
		}
		seen[match[1]] = entry.Name()
		count++
	}
	for i := 1; i <= count; i++ {
		version := fmt.Sprintf("%05d", i)
		if _, ok := seen[version]; !ok {
			t.Fatalf("migration version %s is missing", version)
		}
	}
}
