package payments

import "testing"

func TestConfigFromLookupRequiresAllSettings(t *testing.T) {
	complete := map[string]string{
		"STRIPE_SECRET_KEY":     "sk_test_abc",
		"STRIPE_WEBHOOK_SECRET": "whsec_abc",
		"BASE_URL":              "https://realtalk.test/",
	}

	tests := []struct {
		name    string
		missing string
	}{
		{name: "complete"},
		{name: "missing secret key", missing: "STRIPE_SECRET_KEY"},
		{name: "missing webhook secret", missing: "STRIPE_WEBHOOK_SECRET"},
		{name: "missing base url", missing: "BASE_URL"},
	}

	for _, test := range tests {
		t.Run(test.name, func(t *testing.T) {
			values := map[string]string{}
			for k, v := range complete {
				values[k] = v
			}
			delete(values, test.missing)

			cfg, err := configFromLookup(func(key string) string { return values[key] })
			if test.missing != "" {
				if err == nil {
					t.Fatal("expected an error")
				}
				return
			}
			if err != nil {
				t.Fatal(err)
			}
			if cfg.BaseURL != "https://realtalk.test" {
				t.Fatalf("base URL was not trimmed: %q", cfg.BaseURL)
			}
		})
	}
}
