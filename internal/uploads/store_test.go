package uploads

import (
	"context"
	"errors"
	"net/url"
	"strings"
	"testing"
	"time"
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

func presignTestPNG(t *testing.T, env map[string]string) (string, *url.URL) {
	t.Helper()
	config, err := configFromLookup(lookupFrom(env))
	if err != nil {
		t.Fatalf("configFromLookup: %v", err)
	}
	presigner, err := NewS3Presigner(config)
	if err != nil {
		t.Fatalf("NewS3Presigner: %v", err)
	}
	signed, err := presigner.PresignPut(context.Background(), ObjectUpload{
		Key:         "users/a/b.png",
		ContentType: ContentTypePNG,
		SizeBytes:   1234,
		Lifetime:    5 * time.Minute,
	})
	if err != nil {
		t.Fatalf("PresignPut: %v", err)
	}
	parsed, err := url.Parse(signed)
	if err != nil {
		t.Fatalf("parse %q: %v", signed, err)
	}
	return signed, parsed
}

func TestS3PresignerUsesVirtualHostedURLsByDefault(t *testing.T) {
	signed, parsed := presignTestPNG(t, completeEnv())
	if parsed.Host != "realtalk-uploads.account.r2.cloudflarestorage.com" || parsed.Path != "/users/a/b.png" {
		t.Fatalf("url = %s", signed)
	}
}

func TestS3PresignerUsesPathStyleWhenForced(t *testing.T) {
	env := completeEnv()
	env["S3_FORCE_PATH_STYLE"] = "true"
	signed, parsed := presignTestPNG(t, env)
	if parsed.Host != "account.r2.cloudflarestorage.com" || parsed.Path != "/realtalk-uploads/users/a/b.png" {
		t.Fatalf("url = %s", signed)
	}
}

func TestS3PresignerSignsContentTypeAndLengthIntoTheURL(t *testing.T) {
	signed, parsed := presignTestPNG(t, completeEnv())
	query := parsed.Query()
	if query.Get("X-Amz-Expires") != "300" {
		t.Fatalf("X-Amz-Expires = %q", query.Get("X-Amz-Expires"))
	}
	signedHeaders := query.Get("X-Amz-SignedHeaders")
	for _, header := range []string{"content-length", "content-type", "host"} {
		if !strings.Contains(signedHeaders, header) {
			t.Fatalf("signed headers %q missing %s", signedHeaders, header)
		}
	}
	if strings.Contains(signed, "test-secret-key") {
		t.Fatalf("signed URL leaks the secret key")
	}
	if query.Has("x-amz-sdk-checksum-algorithm") {
		t.Fatalf("signed URL requires a checksum the client won't send")
	}
}
