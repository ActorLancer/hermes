package cmd

import (
	"github.com/spf13/cobra"

	"hermes/services-go/tbox/internal/captcha"
	"hermes/services-go/tbox/internal/result"
)

var (
	imagePath  string
	base64Data string
)

var captchaCmd = &cobra.Command{
	Use:   "captcha",
	Short: "Solve CAPTCHA images via OCR",
	Long:  "Extract numeric digits from CAPTCHA images using OpenCV + Tesseract OCR.",
}

var captchaSolveCmd = &cobra.Command{
	Use:   "solve",
	Short: "Solve a CAPTCHA image and return the digits",
	Long: `Extract numeric digits from a CAPTCHA image. Input can be a PNG file
or a base64-encoded PNG string.

Examples:
  tbox captcha solve --image captcha.png
  tbox captcha solve --base64 iVBORw0KGgo...`,
	RunE: func(cmd *cobra.Command, args []string) error {
		solver, err := captcha.NewSolver()
		if err != nil {
			res := result.Error(err.Error())
			return res.Format(outputFmt)
		}

		var solveResult *captcha.SolveResult

		switch {
		case imagePath != "":
			solveResult, err = solver.SolveImage(imagePath)
		case base64Data != "":
			solveResult, err = solver.SolveBase64(base64Data)
		default:
			res := result.Error("either --image or --base64 is required")
			return res.Format(outputFmt)
		}

		if err != nil {
			res := result.Error(err.Error())
			return res.Format(outputFmt)
		}

		res := result.Success(result.CaptchaOutput{Code: solveResult.Code})
		return res.Format(outputFmt)
	},
}

func init() {
	captchaSolveCmd.Flags().StringVarP(&imagePath, "image", "i", "", "Path to PNG CAPTCHA image file")
	captchaSolveCmd.Flags().StringVarP(&base64Data, "base64", "b", "", "Base64-encoded PNG CAPTCHA image")
	captchaCmd.AddCommand(captchaSolveCmd)
	RootCmd.AddCommand(captchaCmd)
}
