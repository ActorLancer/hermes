package cmd

import (
	"github.com/spf13/cobra"

	"hermes/services-go/tbox/internal/extractor"
	"hermes/services-go/tbox/internal/result"
)

var customPattern string

var emailCmd = &cobra.Command{
	Use:   "email",
	Short: "Read emails and extract verification codes",
	Long:  "Retrieve emails from a configured inbox and extract verification codes.",
}

var emailLatestCmd = &cobra.Command{
	Use:   "latest <email-address>",
	Short: "Get the latest email from an inbox",
	Long:  "Retrieve the most recent email from the specified inbox, including subject, body, sender, and recipient.",
	Args:  cobra.ExactArgs(1),
	RunE: func(cmd *cobra.Command, args []string) error {
		emailAddress := args[0]
		email, err := mailClient.GetLatestEmail(emailAddress)
		if err != nil {
			res := result.Error(err.Error())
			return res.Format(outputFmt)
		}
		out := result.EmailOutput{
			ID:        email.ID,
			Subject:   email.Subject,
			Body:      email.Body,
			From:      email.From,
			To:        email.To,
			CreatedAt: email.CreatedAt,
		}
		res := result.Success(out)
		return res.Format(outputFmt)
	},
}

var emailExtractCmd = &cobra.Command{
	Use:   "extract <email-address>",
	Short: "Extract verification code from the latest email",
	Long:  "Retrieve the latest email and extract a verification code using built-in regex rules or a custom regex pattern.",
	Args:  cobra.ExactArgs(1),
	RunE: func(cmd *cobra.Command, args []string) error {
		emailAddress := args[0]
		email, err := mailClient.GetLatestEmail(emailAddress)
		if err != nil {
			res := result.Error(err.Error())
			return res.Format(outputFmt)
		}

		var code *extractor.Code
		if customPattern != "" {
			code, err = extractor.ExtractWithPattern(email.Body, email.Subject, customPattern)
			if err != nil {
				res := result.Errorf("extract with custom pattern: %v", err)
				return res.Format(outputFmt)
			}
		} else {
			code, err = extractor.Extract(email.Body, email.Subject)
			if err != nil {
				res := result.Errorf("extract code: %v", err)
				return res.Format(outputFmt)
			}
		}
		if code == nil {
			res := result.Error("no verification code found in the latest email")
			return res.Format(outputFmt)
		}

		out := result.ExtractOutput{
			Code: code.Code,
			Email: result.EmailOutput{
				ID:        email.ID,
				Subject:   email.Subject,
				Body:      email.Body,
				From:      email.From,
				To:        email.To,
				CreatedAt: email.CreatedAt,
			},
		}
		res := result.Success(out)
		return res.Format(outputFmt)
	},
}

func init() {
	emailExtractCmd.Flags().StringVarP(&customPattern, "pattern", "p", "", "Custom regex pattern for verification code extraction")
	emailCmd.AddCommand(emailLatestCmd)
	emailCmd.AddCommand(emailExtractCmd)
}
