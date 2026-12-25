// UniFFI needs to see the complete impl when its export attribute expands.
// Each client supplies its own execute and execute_data paths.
macro_rules! export_operations {
    ($client:ident) => {
        operations::export_operations! {
            $client
            text {
                render_svg => Svg,
                render_ascii => Ascii,
                parse_json => SemanticJson,
                layout_json => LayoutJson,
                draw_list_json => DrawListJson,
                edge_geometry_json => EdgeGeometryJson,
                svg_plan_json => SvgPlanJson,
                analyze_json => AnalysisJson,
                analysis_facts_json => AnalysisFactsJson,
            }
            document {
                analyze_document_json => DocumentAnalysisJson,
                analyze_document_facts_json => DocumentAnalysisFactsJson,
            }
            binary {
                render_png => Png,
                render_jpeg => Jpeg,
                render_pdf => Pdf,
                draw_list_binary => DrawListBin,
            }
            result {
                render_png_result => Png,
                render_jpeg_result => Jpeg,
                render_pdf_result => Pdf,
                render_ascii_result => Ascii,
            }
        }
    };
    (
        $client:ident
        text { $($text:ident => $text_key:ident,)* }
        document { $($document:ident => $document_key:ident,)* }
        binary { $($binary:ident => $binary_key:ident,)* }
        result { $($result:ident => $result_key:ident,)* }
    ) => {
        #[uniffi::export]
        #[allow(
            clippy::result_large_err,
            reason = "UniFFI exports MermanError by value"
        )]
        impl $client {
            $(
                pub fn $text(
                    &self,
                    source: String,
                    options_json: Option<String>,
                ) -> Result<String, MermanError> {
                    let request = operation_request(OperationKey::$text_key, source, options_json);
                    string_operation_output(self.execute_data(request))
                }
            )*

            $(
                pub fn $document(
                    &self,
                    source: String,
                    uri: String,
                    options_json: Option<String>,
                ) -> Result<String, MermanError> {
                    let request = operation_request_with_uri(
                        OperationKey::$document_key, source, uri, options_json,
                    );
                    string_operation_output(self.execute_data(request))
                }
            )*

            $(
                pub fn $binary(
                    &self,
                    source: String,
                    options_json: Option<String>,
                ) -> Result<Vec<u8>, MermanError> {
                    self.execute_data(operation_request(OperationKey::$binary_key, source, options_json))
                }
            )*

            $(
                pub fn $result(
                    &self,
                    source: String,
                    options_json: Option<String>,
                ) -> Result<MermanOperationResult, MermanError> {
                    self.execute(operation_request(OperationKey::$result_key, source, options_json))
                }
            )*

            /// Renders SVG and returns its bytes and operation metadata.
            #[uniffi::method(default(options_json = None))]
            pub fn render_svg_result(
                &self,
                source: String,
                options_json: Option<String>,
            ) -> Result<MermanOperationResult, MermanError> {
                self.execute(operation_request(OperationKey::Svg, source, options_json))
            }

            pub fn validate(
                &self,
                source: String,
                options_json: Option<String>,
            ) -> Result<MermanValidationResult, MermanError> {
                let request = operation_request(OperationKey::ValidationJson, source, options_json);
                validation_operation_output(self.execute_data(request))
            }
        }
    };
}

pub(super) use export_operations;
