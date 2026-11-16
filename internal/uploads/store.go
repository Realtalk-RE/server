package uploads

import (
	"context"
	"errors"
	"fmt"
	"os"
	"slices"
	"strings"

	"github.com/aws/aws-sdk-go-v2/aws"
	"github.com/aws/aws-sdk-go-v2/credentials"
	"github.com/aws/aws-sdk-go-v2/service/s3"
)

func ConfigFromEnv() (Config, error) {
	return configFromLookup(os.Getenv)
}

func configFromLookup(lookup func(string) string) (Config, error) {
	config := Config{
		Endpoint:        strings.TrimSpace(lookup("S3_ENDPOINT")),
		Bucket:          strings.TrimSpace(lookup("S3_BUCKET")),
		Region:          strings.TrimSpace(lookup("S3_REGION")),
		AccessKeyID:     strings.TrimSpace(lookup("S3_ACCESS_KEY_ID")),
		SecretAccessKey: strings.TrimSpace(lookup("S3_SECRET_ACCESS_KEY")),
		ForcePathStyle:  strings.EqualFold(strings.TrimSpace(lookup("S3_FORCE_PATH_STYLE")), "true"),
	}
	required := map[string]string{
		"S3_ENDPOINT":          config.Endpoint,
		"S3_BUCKET":            config.Bucket,
		"S3_ACCESS_KEY_ID":     config.AccessKeyID,
		"S3_SECRET_ACCESS_KEY": config.SecretAccessKey,
	}
	var missing []string
	for name, value := range required {
		if value == "" {
			missing = append(missing, name)
		}
	}
	if len(missing) == len(required) {
		return Config{}, ErrUploadsNotConfigured
	}
	if len(missing) > 0 {
		slices.Sort(missing)
		return Config{}, fmt.Errorf("missing %s", strings.Join(missing, ", "))
	}
	if config.Region == "" {
		config.Region = DefaultRegion
	}
	return config, nil
}

type S3Presigner struct {
	bucket string
	client *s3.PresignClient
}

func NewS3Presigner(config Config) (*S3Presigner, error) {
	if config.Endpoint == "" || config.Bucket == "" || config.AccessKeyID == "" || config.SecretAccessKey == "" {
		return nil, errors.New("s3 endpoint, bucket and credentials are required")
	}
	client := s3.New(s3.Options{
		Region:                     config.Region,
		BaseEndpoint:               aws.String(config.Endpoint),
		Credentials:                credentials.NewStaticCredentialsProvider(config.AccessKeyID, config.SecretAccessKey, ""),
		UsePathStyle:               config.ForcePathStyle,
		RequestChecksumCalculation: aws.RequestChecksumCalculationWhenRequired,
	})
	return &S3Presigner{bucket: config.Bucket, client: s3.NewPresignClient(client)}, nil
}

func (presigner *S3Presigner) PresignPut(ctx context.Context, upload ObjectUpload) (string, error) {
	request, err := presigner.client.PresignPutObject(ctx, &s3.PutObjectInput{
		Bucket:        aws.String(presigner.bucket),
		Key:           aws.String(upload.Key),
		ContentType:   aws.String(string(upload.ContentType)),
		ContentLength: aws.Int64(upload.SizeBytes),
	}, s3.WithPresignExpires(upload.Lifetime))
	if err != nil {
		return "", fmt.Errorf("presign put object: %w", err)
	}
	return request.URL, nil
}
