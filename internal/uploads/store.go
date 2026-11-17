package uploads

import (
	"bytes"
	"context"
	"errors"
	"fmt"
	"io"
	"os"
	"slices"
	"strings"

	"github.com/aws/aws-sdk-go-v2/aws"
	"github.com/aws/aws-sdk-go-v2/credentials"
	"github.com/aws/aws-sdk-go-v2/service/s3"
	"github.com/aws/aws-sdk-go-v2/service/s3/types"
)

const ArticleImageRoute = "/api/v1/article-images"

var ErrImageNotFound = errors.New("article picture not found")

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

func isHTTPSLink(link string) bool {
	return strings.HasPrefix(link, "https://") && len(link) > len("https://")
}

func newS3Client(config Config) (*s3.Client, error) {
	if config.Endpoint == "" || config.Bucket == "" || config.AccessKeyID == "" || config.SecretAccessKey == "" {
		return nil, errors.New("s3 endpoint, bucket and credentials are required")
	}
	return s3.New(s3.Options{
		Region:                     config.Region,
		BaseEndpoint:               aws.String(config.Endpoint),
		Credentials:                credentials.NewStaticCredentialsProvider(config.AccessKeyID, config.SecretAccessKey, ""),
		UsePathStyle:               config.ForcePathStyle,
		RequestChecksumCalculation: aws.RequestChecksumCalculationWhenRequired,
	}), nil
}

type S3Presigner struct {
	bucket string
	client *s3.PresignClient
}

func NewS3Presigner(config Config) (*S3Presigner, error) {
	client, err := newS3Client(config)
	if err != nil {
		return nil, err
	}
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

type S3Store struct {
	bucket   string
	linkBase string
	client   *s3.Client
}

func NewS3Store(config Config, linkBase string) (*S3Store, error) {
	client, err := newS3Client(config)
	if err != nil {
		return nil, err
	}
	return &S3Store{bucket: config.Bucket, linkBase: linkBase, client: client}, nil
}

func (store *S3Store) PutObject(ctx context.Context, key string, contentType ContentType, body []byte) error {
	_, err := store.client.PutObject(ctx, &s3.PutObjectInput{
		Bucket:        aws.String(store.bucket),
		Key:           aws.String(key),
		Body:          bytes.NewReader(body),
		ContentLength: aws.Int64(int64(len(body))),
		ContentType:   aws.String(string(contentType)),
	})
	if err != nil {
		return fmt.Errorf("put object %s: %w", key, err)
	}
	return nil
}

func (store *S3Store) GetObject(ctx context.Context, key string) (io.ReadCloser, ContentType, error) {
	output, err := store.client.GetObject(ctx, &s3.GetObjectInput{
		Bucket: aws.String(store.bucket),
		Key:    aws.String(key),
	})
	if err != nil {
		var missing *types.NoSuchKey
		if errors.As(err, &missing) {
			return nil, "", ErrImageNotFound
		}
		return nil, "", fmt.Errorf("get object %s: %w", key, err)
	}
	return output.Body, ContentType(aws.ToString(output.ContentType)), nil
}

func (store *S3Store) PublicURL(key string) string {
	return store.linkBase + "/" + strings.TrimPrefix(key, mirrorKeyPrefix+"/")
}

func NewImageStoreFromEnv() (*S3Store, error) {
	config, err := ConfigFromEnv()
	if err != nil {
		return nil, err
	}
	base, err := pictureLinkBase(os.Getenv)
	if err != nil {
		return nil, err
	}
	return NewS3Store(config, base+ArticleImageRoute)
}

func pictureLinkBase(lookup func(string) string) (string, error) {
	for _, name := range []string{"SITE_URL", "BASE_URL"} {
		base := strings.TrimRight(strings.TrimSpace(lookup(name)), "/")
		if base == "" {
			continue
		}
		if !isHTTPSLink(base) {
			return "", fmt.Errorf("%s must be an absolute https URL for article pictures", name)
		}
		return base, nil
	}
	return "", errors.New("set SITE_URL to the site's https address so article picture links work")
}

func NewImageMirrorFromEnv() (*ImageMirror, error) {
	store, err := NewImageStoreFromEnv()
	if err != nil {
		return nil, err
	}
	return NewImageMirror(store, nil), nil
}
