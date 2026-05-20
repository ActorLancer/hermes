package client

import (
	"bytes"
	"crypto/tls"
	"encoding/json"
	"fmt"
	"io"
	"net/http"
	stdmail "net/mail"
	"net/url"
	"strings"
	"time"

	"github.com/emersion/go-imap"
	imapclient "github.com/emersion/go-imap/client"
	gomail "github.com/emersion/go-message/mail"

	"hermes/services-go/tbox/internal/config"
	"hermes/services-go/tbox/internal/mail"
)

// Client wraps mailbox operations across multiple backends.
type Client struct {
	cfg        *config.Config
	dialer     func(addr string, tlsConfig *tls.Config) (imapConn, error)
	httpClient *http.Client
	sleep      func(d time.Duration)
}

type imapConn interface {
	Login(username, password string) error
	Select(mailbox string, readOnly bool) (*imap.MailboxStatus, error)
	Fetch(seqset *imap.SeqSet, items []imap.FetchItem, ch chan *imap.Message) error
	Logout() error
}

// EmailInfo is the public representation of an email.
type EmailInfo struct {
	ID        string `json:"id" yaml:"id"`
	Subject   string `json:"subject" yaml:"subject"`
	Body      string `json:"body" yaml:"body"`
	From      string `json:"from" yaml:"from"`
	To        string `json:"to" yaml:"to"`
	CreatedAt string `json:"created_at" yaml:"created_at"`
}

type mailpitSearchResponse struct {
	Messages []struct {
		ID string `json:"ID"`
	} `json:"messages"`
}

type mailpitAddress struct {
	Address string `json:"Address"`
	Email   string `json:"Email"`
	Name    string `json:"Name"`
	Mailbox string `json:"Mailbox"`
	Domain  string `json:"Domain"`
}

type mailpitMessageResponse struct {
	ID      string           `json:"ID"`
	Subject string           `json:"Subject"`
	Text    string           `json:"Text"`
	HTML    string           `json:"HTML"`
	From    []mailpitAddress `json:"From"`
	To      []mailpitAddress `json:"To"`
	Created string           `json:"Created"`
}

func New(cfg *config.Config) *Client {
	timeout := 10 * time.Second
	if cfg != nil && cfg.Mailpit.RequestTimeoutSeconds > 0 {
		timeout = time.Duration(cfg.Mailpit.RequestTimeoutSeconds) * time.Second
	}
	return &Client{
		cfg: cfg,
		dialer: func(addr string, tlsConfig *tls.Config) (imapConn, error) {
			return imapclient.DialTLS(addr, tlsConfig)
		},
		httpClient: &http.Client{Timeout: timeout},
		sleep:      time.Sleep,
	}
}

// GetLatestEmail returns the most recent email in the configured inbox.
func (c *Client) GetLatestEmail(email string) (*EmailInfo, error) {
	if c.cfg == nil {
		return nil, fmt.Errorf("config is not initialized")
	}

	if c.sleep != nil {
		c.sleep(time.Duration(c.cfg.RequestDelaySeconds) * time.Second)
	}

	switch strings.ToLower(strings.TrimSpace(c.cfg.MailSource)) {
	case "mailpit":
		return c.getLatestEmailFromMailpit(email)
	case "imap":
		return c.getLatestEmailFromIMAP(email)
	default:
		return nil, fmt.Errorf("unsupported mail source %q", c.cfg.MailSource)
	}
}

func (c *Client) getLatestEmailFromMailpit(email string) (*EmailInfo, error) {
	email = strings.TrimSpace(strings.ToLower(email))
	if email == "" {
		return nil, fmt.Errorf("email address is required")
	}

	baseURL := strings.TrimRight(strings.TrimSpace(c.cfg.Mailpit.BaseURL), "/")
	if baseURL == "" {
		return nil, fmt.Errorf("mailpit.base_url is empty")
	}

	searchURL, err := url.Parse(baseURL + "/api/v1/search")
	if err != nil {
		return nil, fmt.Errorf("parse mailpit search url: %w", err)
	}
	q := searchURL.Query()
	q.Set("query", "to:"+email)
	searchURL.RawQuery = q.Encode()

	searchReq, err := http.NewRequest(http.MethodGet, searchURL.String(), nil)
	if err != nil {
		return nil, fmt.Errorf("build mailpit search request: %w", err)
	}
	searchResp, err := c.httpClient.Do(searchReq)
	if err != nil {
		return nil, fmt.Errorf("mailpit search request failed: %w", err)
	}
	defer searchResp.Body.Close()
	if searchResp.StatusCode != http.StatusOK {
		body, _ := io.ReadAll(searchResp.Body)
		return nil, fmt.Errorf("mailpit search failed status=%d body=%s", searchResp.StatusCode, strings.TrimSpace(string(body)))
	}

	var searchData mailpitSearchResponse
	if err := json.NewDecoder(searchResp.Body).Decode(&searchData); err != nil {
		return nil, fmt.Errorf("decode mailpit search response: %w", err)
	}
	if len(searchData.Messages) == 0 || strings.TrimSpace(searchData.Messages[0].ID) == "" {
		return nil, fmt.Errorf("no emails found in mailpit for %s", email)
	}
	msgID := strings.TrimSpace(searchData.Messages[0].ID)

	msgURL := fmt.Sprintf("%s/api/v1/message/%s", baseURL, url.PathEscape(msgID))
	msgReq, err := http.NewRequest(http.MethodGet, msgURL, nil)
	if err != nil {
		return nil, fmt.Errorf("build mailpit message request: %w", err)
	}
	msgResp, err := c.httpClient.Do(msgReq)
	if err != nil {
		return nil, fmt.Errorf("mailpit message request failed: %w", err)
	}
	defer msgResp.Body.Close()
	if msgResp.StatusCode != http.StatusOK {
		body, _ := io.ReadAll(msgResp.Body)
		return nil, fmt.Errorf("mailpit message fetch failed status=%d body=%s", msgResp.StatusCode, strings.TrimSpace(string(body)))
	}

	var msg mailpitMessageResponse
	if err := json.NewDecoder(msgResp.Body).Decode(&msg); err != nil {
		return nil, fmt.Errorf("decode mailpit message response: %w", err)
	}

	body := strings.TrimSpace(msg.Text)
	if body == "" {
		body = strings.TrimSpace(msg.HTML)
	}
	if body == "" {
		body = ""
	}

	id := strings.TrimSpace(msg.ID)
	if id == "" {
		id = msgID
	}

	return &EmailInfo{
		ID:        id,
		Subject:   strings.TrimSpace(msg.Subject),
		Body:      body,
		From:      firstMailpitAddress(msg.From),
		To:        firstMailpitAddress(msg.To),
		CreatedAt: strings.TrimSpace(msg.Created),
	}, nil
}

func firstMailpitAddress(addrs []mailpitAddress) string {
	if len(addrs) == 0 {
		return ""
	}
	a := addrs[0]
	if v := strings.TrimSpace(a.Address); v != "" {
		return v
	}
	if v := strings.TrimSpace(a.Email); v != "" {
		return v
	}
	mb := strings.TrimSpace(a.Mailbox)
	dm := strings.TrimSpace(a.Domain)
	if mb != "" && dm != "" {
		return mb + "@" + dm
	}
	return ""
}

func (c *Client) getLatestEmailFromIMAP(email string) (*EmailInfo, error) {
	account, err := c.cfg.FindMailAccount(email)
	if err != nil {
		return nil, err
	}
	settings, err := mail.ResolveConnectionSettings(mail.AccountConfig{
		Provider:          account.Provider,
		Email:             account.Email,
		Region:            account.Region,
		IMAPHostOverride:  account.IMAPHostOverride,
		AutoInferProvider: account.AutoInferProvider,
	})
	if err != nil {
		return nil, fmt.Errorf("resolve provider settings for %s: %w", account.Email, err)
	}

	conn, err := c.dialer(settings.IMAPAddress(), &tls.Config{ServerName: settings.TLSServerName})
	if err != nil {
		return nil, fmt.Errorf("connect %s imap (%s): %w", settings.Provider, settings.IMAPAddress(), err)
	}
	defer conn.Logout()

	credentials, err := mail.StrategyForMode(settings.AuthMode).Build(account.Email, account.AuthCode)
	if err != nil {
		return nil, fmt.Errorf("prepare auth for provider %s: %w", settings.Provider, err)
	}

	if err := conn.Login(credentials.Username, credentials.Secret); err != nil {
		return nil, fmt.Errorf("imap login failed for %s: %w", account.Email, err)
	}

	mbox, err := conn.Select("INBOX", true)
	if err != nil {
		return nil, fmt.Errorf("select inbox: %w", err)
	}
	if mbox.Messages == 0 {
		return nil, fmt.Errorf("no emails found in inbox %s", account.Email)
	}

	seqset := new(imap.SeqSet)
	seqset.AddNum(mbox.Messages)

	section := &imap.BodySectionName{}
	items := []imap.FetchItem{imap.FetchEnvelope, imap.FetchInternalDate, imap.FetchUid, section.FetchItem()}

	messages := make(chan *imap.Message, 1)
	if err := conn.Fetch(seqset, items, messages); err != nil {
		return nil, fmt.Errorf("fetch latest email: %w", err)
	}

	msg := <-messages
	if msg == nil {
		return nil, fmt.Errorf("latest email not found for %s", account.Email)
	}

	body, err := parseBody(msg, section)
	if err != nil {
		return nil, fmt.Errorf("parse latest email body: %w", err)
	}

	subject := ""
	from := ""
	to := ""
	createdAt := msg.InternalDate.Format(time.RFC3339)
	uid := fmt.Sprintf("%d", msg.Uid)

	if msg.Envelope != nil {
		subject = strings.TrimSpace(msg.Envelope.Subject)
		from = firstAddress(msg.Envelope.From)
		to = firstAddress(msg.Envelope.To)
		if !msg.Envelope.Date.IsZero() {
			createdAt = msg.Envelope.Date.Format(time.RFC3339)
		}
	}

	return &EmailInfo{
		ID:        uid,
		Subject:   subject,
		Body:      body,
		From:      from,
		To:        to,
		CreatedAt: createdAt,
	}, nil
}

func firstAddress(addrs []*imap.Address) string {
	if len(addrs) == 0 || addrs[0] == nil {
		return ""
	}
	mailbox := strings.TrimSpace(addrs[0].MailboxName)
	host := strings.TrimSpace(addrs[0].HostName)
	if mailbox == "" || host == "" {
		return ""
	}
	return mailbox + "@" + host
}

func parseBody(msg *imap.Message, section *imap.BodySectionName) (string, error) {
	literal := msg.GetBody(section)
	if literal == nil {
		return "", fmt.Errorf("email body is empty")
	}

	raw, err := io.ReadAll(literal)
	if err != nil {
		return "", fmt.Errorf("read body literal: %w", err)
	}
	if len(raw) == 0 {
		return "", fmt.Errorf("email body is empty")
	}

	parsedBody, err := parseBodyWithMime(raw)
	if err == nil && strings.TrimSpace(parsedBody) != "" {
		return strings.TrimSpace(parsedBody), nil
	}

	msgRaw, err := stdmail.ReadMessage(bytes.NewReader(raw))
	if err != nil {
		return strings.TrimSpace(string(raw)), nil
	}
	fallbackBody, err := io.ReadAll(msgRaw.Body)
	if err != nil {
		return strings.TrimSpace(string(raw)), nil
	}
	if strings.TrimSpace(string(fallbackBody)) == "" {
		return strings.TrimSpace(string(raw)), nil
	}
	return strings.TrimSpace(string(fallbackBody)), nil
}

func parseBodyWithMime(raw []byte) (string, error) {
	mr, err := gomail.CreateReader(bytes.NewReader(raw))
	if err != nil {
		return "", err
	}

	var plainTextBody string
	var htmlBody string

	for {
		part, err := mr.NextPart()
		if err == io.EOF {
			break
		}
		if err != nil {
			return "", err
		}

		h, ok := part.Header.(*gomail.InlineHeader)
		if !ok {
			continue
		}

		contentType, _, _ := h.ContentType()
		partBytes, err := io.ReadAll(part.Body)
		if err != nil {
			return "", err
		}
		text := strings.TrimSpace(string(partBytes))
		if text == "" {
			continue
		}

		if strings.HasPrefix(contentType, "text/plain") && plainTextBody == "" {
			plainTextBody = text
			continue
		}
		if strings.HasPrefix(contentType, "text/html") && htmlBody == "" {
			htmlBody = text
		}
	}

	if plainTextBody != "" {
		return plainTextBody, nil
	}
	if htmlBody != "" {
		return htmlBody, nil
	}
	return "", nil
}
