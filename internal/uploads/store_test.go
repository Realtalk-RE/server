package uploads

import (
	"errors"
	"testing"
)

func lookupFrom(values map[string]string) func(string) string {
	return func(name string) string { return values[name] }
}

func completeEnv() map[string]string {
	return map[string]string{
		"S3_ENDPOINT":          "https://account.r2.cloudflarestorage.com",
		"S3_BUCKET":            "realtalk-uploads",
		"S3_ACCESS_KEY_ID":     "test-access-key",
		"S3_SECRET_ACCESS_KEY": "test-secret-key",
	}
}

func TestConfigWithNoS3VariablesMeansUploadsAreOff(t *testing.T) {
	_, err := configFromLookup(lookupFrom(nil))
	if !errors.Is(err, ErrUploadsNotConfigured) {
		t.Fatalf("err = %v; want ErrUploadsNotConfigured", err)
	}
}

func TestConfigWithSomeS3VariablesNamesTheMissingOnes(t *testing.T) {
	env := completeEnv()
	delete(env, "S3_BUCKET")
	delete(env, "S3_SECRET_ACCESS_KEY")
	_, err := configFromLookup(lookupFrom(env))
	if err == nil || errors.Is(err, ErrUploadsNotConfigured) {
		t.Fatalf("err = %v; want a missing-variable error", err)
	}
	if err.Error() != "missing S3_BUCKET, S3_SECRET_ACCESS_KEY" {
		t.Fatalf("err = %q", err.Error())
	}
}

func TestConfigDefaultsRegionToAuto(t *testing.T) {
	config, err := configFromLookup(lookupFrom(completeEnv()))
	if err != nil {
		t.Fatalf("configFromLookup: %v", err)
	}
	if config.Region != DefaultRegion {
		t.Fatalf("region = %q; want %q", config.Region, DefaultRegion)
	}
}
