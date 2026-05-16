package cmd

import (
	"github.com/spf13/cobra"

	"hermes/services-go/tbox/internal/client"
	"hermes/services-go/tbox/internal/config"
)

var (
	cfg        *config.Config
	mailClient *client.Client
	outputFmt  string
	cfgFile    string
)

// RootCmd is the base command for tbox.
var RootCmd = &cobra.Command{
	Use:   "tbox",
	Short: "Test automation toolbox for MailSlurp email operations",
	Long: `tbox is a CLI tool for test automation that manages MailSlurp inboxes
and extracts email verification codes. Used by integration test scripts
to automate registration/login flows requiring email verification.`,
	PersistentPreRunE: func(cmd *cobra.Command, args []string) error {
		var err error
		cfg, err = config.Load(cfgFile)
		if err != nil {
			return err
		}
		mailClient = client.New(cfg)
		return nil
	},
}

func init() {
	RootCmd.PersistentFlags().StringVarP(&outputFmt, "output", "o", "json", "Output format: json, yaml")
	RootCmd.PersistentFlags().StringVar(&cfgFile, "config", "", "Config file path")
	RootCmd.AddCommand(inboxCmd)
	RootCmd.AddCommand(emailCmd)
}
