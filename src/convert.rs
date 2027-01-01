use std::fs;
use std::io::{BufWriter, Cursor, Read, Write};
use std::path::Path;
#[cfg(not(target_arch = "wasm32"))]
use std::time::Instant;
#[cfg(target_arch = "wasm32")]
use web_time::Instant;

use serde::Serialize;

use crate::error::{Error, Result};
use crate::ir::{IDENTITY, Matrix, Node, Page, TextAnchor, compose};
use crate::svg::{SvgOptions, write_page};

const FORMAT_SNIFF_BYTES: u64 = 4096;

pub(crate) fn read_limited_file(path: &Path, max_bytes: u64, context: &str) -> Result<Vec<u8>> {
    let mut file = fs::File::open(path)?;
    let mut bytes = Vec::new();
    Read::take(&mut file, max_bytes.saturating_add(1)).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > max_bytes {
        return Err(Error::LimitExceeded(format!(
            "{context} exceeds maximum bytes ({max_bytes})"
        )));
    }
    Ok(bytes)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum SourceFormat {
    Pdf,
    #[serde(rename = "fdf")]
    Fdf,
    #[serde(rename = "xfdf")]
    Xfdf,
    #[serde(rename = "landxml")]
    LandXml,
    #[serde(rename = "mathml")]
    Mathml,
    /// OpenDocument Formula (LibreOffice Math `.odf`, flat `.fodf`).
    #[serde(rename = "odf")]
    OdfFormula,
    #[serde(rename = "xmp")]
    Xmp,
    #[serde(rename = "xdp")]
    Xdp,
    #[serde(rename = "spreadsheetml")]
    Spreadsheetml,
    ProjectXml,
    Xml,
    Bpmn,
    Dmn,
    Cmmn,
    Reqif,
    Xmi,
    Ppt,
    Pptx,
    Xls,
    Xlsb,
    Xlsx,
    Doc,
    GeoJson,
    GeoJsonSeq,
    TopoJson,
    Geopackage,
    GeoRss,
    Feed,
    Gml,
    CityGml,
    CityJson,
    GraphGml,
    Gpx,
    Wkt,
    Kml,
    Kmz,
    Shapefile,
    Dbf,
    #[serde(rename = "esri_ascii_grid")]
    EsriAsciiGrid,
    #[serde(rename = "properties")]
    Properties,
    #[serde(rename = "plist")]
    Plist,
    #[serde(rename = "premis")]
    Premis,
    Docx,
    Drawio,
    Dxf,
    Gerber,
    #[serde(rename = "kicad_pcb")]
    KicadPcb,
    #[serde(rename = "kicad_sch_legacy")]
    KicadSchLegacy,
    #[serde(rename = "kicad_sch")]
    KicadSch,
    #[serde(rename = "ltspice_asc")]
    LtspiceAsc,
    #[serde(rename = "eagle_sch")]
    EagleSch,
    Hpgl,
    Dot,
    Mermaid,
    Markdown,
    /// Logs, settings, scripts and source code, shown exactly as written.
    Text,
    Chart,
    Json,
    JsonLd,
    #[serde(rename = "iiif")]
    Iiif,
    JsonSeq,
    Graphml,
    Gexf,
    Xgmml,
    Toml,
    Yaml,
    Bib,
    Tex,
    Qr,
    Raster,
    Jpeg2000,
    Gcode,
    Excellon,
    Stl,
    Simulation,
    Gltf,
    Collada,
    X3d,
    Vrml,
    Step,
    /// SXF (P21) drawings: Part 21 in the AP202 `ASSOCIATIVE_DRAUGHTING` schema.
    Sxf,
    /// SXF (SFC) drawings: Part 21 whose DATA section carries SXF feature
    /// comments.
    Sfc,
    Obj,
    Ply,
    Pcd,
    Pts,
    Ptx,
    Xyz,
    E57,
    Las,
    Unv,
    Csv,
    Emf,
    Excalidraw,
    PlantUml,
    D2,
    ThreeMf,
    Iges,
    Ifc,
    IfcXml,
    IfcZip,
    Html,
    Docbook,
    #[serde(rename = "dublin-core")]
    DublinCore,
    #[serde(rename = "iso19115")]
    Iso19115,
    #[serde(rename = "ubl")]
    Ubl,
    #[serde(rename = "xbrl")]
    Xbrl,
    Dif,
    Dita,
    #[serde(rename = "ead")]
    Ead,
    #[serde(rename = "eac-cpf")]
    EacCpf,
    Fasta,
    Fastq,
    Pdb,
    Hwpx,
    Xmind,
    Nifti,
    Fits,
    Gff3,
    Gtf,
    Mrc,
    Netcdf,
    Sqlite,
    Sylk,
    Cif,
    #[serde(rename = "cml")]
    Cml,
    #[serde(rename = "rdf-xml")]
    RdfXml,
    #[serde(rename = "bcfzip")]
    Bcfzip,
    #[serde(rename = "flat-opc")]
    FlatOpc,
    #[serde(rename = "aasx")]
    Aasx,
    #[serde(rename = "openscad")]
    OpenScad,
    #[serde(rename = "amf")]
    Amf,
    #[serde(rename = "plmxml")]
    PlmXml,
    #[serde(rename = "stepxml")]
    StepXml,
    #[serde(rename = "qif")]
    Qif,
    #[serde(rename = "b2mml")]
    B2mml,
    #[serde(rename = "jdf")]
    Jdf,
    #[serde(rename = "xjdf")]
    Xjdf,
    #[serde(rename = "tmx")]
    Tmx,
    #[serde(rename = "tbx")]
    Tbx,
    #[serde(rename = "gbxml")]
    GbXml,
    #[serde(rename = "idml")]
    Idml,
    #[serde(rename = "oaipmh")]
    OaiPmh,
    #[serde(rename = "onix")]
    Onix,
    #[serde(rename = "xpdl")]
    Xpdl,
    Mol2,
    Turtle,
    Eps,
    Epub,
    Fb2,
    Mobi,
    Eml,
    Emlx,
    Mbox,
    Mhtml,
    #[serde(rename = "mets")]
    Mets,
    #[serde(rename = "mods")]
    Mods,
    Msg,
    Ical,
    Vcalendar,
    Vcard,
    Vcf,
    Wig,
    Odt,
    Ods,
    Odp,
    Odg,
    Visio,
    Rtf,
    Xps,
    Tiff,
    Dicom,
    #[serde(rename = "dicom-sr")]
    DicomSr,
    DicomDir,
    Rxn,
    Mol,
    Sdf,
    Cbz,
    Abaqus,
    Nastran,
    #[serde(rename = "op2")]
    Op2,
    LsDyna,
    Jupyter,
    Jats,
    #[serde(rename = "tei")]
    Tei,
    Quarto,
    Medit,
    Off,
    Asciidoc,
    Arff,
    Bed,
    BedGraph,
    Rst,
    Org,
    Sam,
    #[serde(rename = "s1000d")]
    S1000d,
    Maf,
    #[serde(rename = "marcxml")]
    Marcxml,
    #[serde(rename = "marc21")]
    Marc,
    Po,
    Srt,
    Ttml,
    Vtt,
    Ass,
    Xliff,
    Svg,
    Su2,
    OpenFoam,
    OpenDrive,
    OpenCrg,
    OpenScenario,
    #[serde(rename = "openlabel")]
    OpenLabel,
    #[serde(rename = "openfoam-field")]
    OpenFoamField,
    Tecplot,
    Ensight,
    Plot3d,
    Newick,
    Stockholm,
    Clustal,
    Nexus,
    Genbank,
    Embl,
    Uniprot,
    Ris,
    Spice,
    #[serde(rename = "openapi")]
    Openapi,
    #[serde(rename = "asyncapi")]
    Asyncapi,
    #[serde(rename = "alto")]
    Alto,
    Wsdl,
    #[serde(rename = "opml")]
    Opml,
    #[serde(rename = "jsonschema")]
    JsonSchema,
    Cdb,
    Har,
    Warc,
    Wacz,
    Postman,
    Graphql,
    Protobuf,
    Kubernetes,
    Compose,
    #[serde(rename = "github-actions")]
    GithubActions,
    Junit,
    Sarif,
    #[serde(rename = "terraform-plan")]
    TerraformPlan,
    CycloneDx,
    Spdx,
    #[serde(rename = "stix-json")]
    StixJson,
    #[serde(rename = "taxii-json")]
    TaxiiJson,
    Coverage,
    #[serde(rename = "csl-json")]
    CslJson,
    Lcov,
    JsonPatch,
    JsonMergePatch,
    JsonFeed,
    #[serde(rename = "cloudevents")]
    CloudEvents,
    #[serde(rename = "fhir-json")]
    FhirJson,
    #[serde(rename = "fhir-xml")]
    FhirXml,
    #[serde(rename = "cda")]
    Cda,
    #[serde(rename = "iso20022")]
    Iso20022,
    #[serde(rename = "sbml")]
    Sbml,
    #[serde(rename = "cellml")]
    Cellml,
    #[serde(rename = "ocel-xml")]
    OcelXml,
    #[serde(rename = "energyplus-idf")]
    EnergyPlusIdf,
    #[serde(rename = "energyplus-epw")]
    EnergyPlusEpw,
    #[serde(rename = "rinex")]
    Rinex,
    #[serde(rename = "sat")]
    Sat,
    #[serde(rename = "sedml")]
    Sedml,
    #[serde(rename = "sbgnml")]
    Sbgnml,
    #[serde(rename = "omex")]
    Omex,
    #[serde(rename = "xdmf")]
    Xdmf,
    #[serde(rename = "pvd")]
    Pvd,
    #[serde(rename = "fds")]
    Fds,
    #[serde(rename = "abiword")]
    Abiword,
    #[serde(rename = "neuroml")]
    Neuroml,
    #[serde(rename = "biopax")]
    Biopax,
    #[serde(rename = "xsd")]
    Xsd,
    #[serde(rename = "xslt")]
    Xslt,
    #[serde(rename = "xsl-fo")]
    XslFo,
    #[serde(rename = "hdf5")]
    Hdf5,
    #[serde(rename = "cgns")]
    Cgns,
    #[serde(rename = "exodus")]
    Exodus,
    #[serde(rename = "iwork")]
    Iwork,
    #[serde(rename = "dwg")]
    Dwg,
    #[serde(rename = "3dm")]
    Rhino3dm,
    #[serde(rename = "access")]
    Access,
    #[serde(rename = "3dxml")]
    ThreeDXml,
    #[serde(rename = "ipc2581")]
    Ipc2581,
    #[serde(rename = "jt")]
    Jt,
    #[serde(rename = "vsd")]
    Vsd,
    #[serde(rename = "xproc")]
    Xproc,
    #[serde(rename = "wadl")]
    Wadl,
    #[serde(rename = "opensearch")]
    OpenSearch,
    #[serde(rename = "saml")]
    Saml,
    #[serde(rename = "xacml")]
    Xacml,
    Avro,
    #[serde(rename = "otlp-json")]
    OtlpJson,
    #[serde(rename = "ocel-json")]
    OcelJson,
    #[serde(rename = "json-api")]
    JsonApi,
}

#[cfg(not(target_arch = "wasm32"))]
impl SourceFormat {
    pub fn detect(path: &Path) -> Result<Self> {
        Self::detect_then(path, &mut |path| Self::detect_from_content(path))
    }

    /// The checks of [`SourceFormat::detect`] on the file name, its endings
    /// and its extension. When none of them decides, `unnamed` does: for
    /// `detect` that is the content sniffing of
    /// [`SourceFormat::detect_from_content`].
    fn detect_then(path: &Path, unnamed: &mut dyn FnMut(&Path) -> Result<Self>) -> Result<Self> {
        let filename = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();

        if let Some(format) = format_of_file_name(PUBLISHING_EXCHANGE_FORMATS, &filename) {
            return Ok(format);
        }
        if let Some(format) = format_of_file_name(ENGINEERING_DATA_FORMATS, &filename) {
            return Ok(format);
        }
        if let Some(format) = format_of_file_name(EXCHANGE_RECORD_FORMATS, &filename) {
            return Ok(format);
        }
        if let Some(format) = format_of_file_name(SYSTEMS_BIOLOGY_FORMATS, &filename) {
            return Ok(format);
        }
        if let Some(format) = format_of_file_name(PRODUCT_DATA_FORMATS, &filename) {
            return Ok(format);
        }
        if let Some(format) = format_of_file_name(XML_TOOLING_FORMATS, &filename) {
            return Ok(format);
        }
        if let Some(format) = format_of_file_name(WEB_SERVICE_FORMATS, &filename) {
            return Ok(format);
        }

        let in_github_workflows = path
            .parent()
            .and_then(Path::file_name)
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.eq_ignore_ascii_case("workflows"))
            && path
                .parent()
                .and_then(Path::parent)
                .and_then(Path::file_name)
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.eq_ignore_ascii_case(".github"));
        if in_github_workflows
            && path
                .extension()
                .and_then(|value| value.to_str())
                .is_some_and(|value| {
                    value.eq_ignore_ascii_case("yaml") || value.eq_ignore_ascii_case("yml")
                })
        {
            return Ok(Self::GithubActions);
        }
        // A JUnit report by convention; this rule is why the checks below
        // cannot move in front of the families above.
        if filename.starts_with("test-") && filename.ends_with(".xml") {
            return Ok(Self::Junit);
        }
        if let Some(format) = format_of_file_name(TEST_REPORT_FORMATS, &filename) {
            return Ok(format);
        }
        if let Some(format) = format_of_file_name(SOLVER_DATA_FORMATS, &filename) {
            return Ok(format);
        }
        if let Some(format) = format_of_file_name(JSON_RECORD_FORMATS, &filename) {
            return Ok(format);
        }
        if let Some(format) = format_of_file_name(BUILD_REPORT_FORMATS, &filename) {
            return Ok(format);
        }
        if let Some(format) = format_of_file_name(THREAT_INTELLIGENCE_FORMATS, &filename) {
            return Ok(format);
        }
        if let Some(format) = format_of_file_name(ASAM_OPENX_FORMATS, &filename) {
            return Ok(format);
        }
        if let Some(format) = format_of_file_name(STANDARD_DOCUMENT_FORMATS, &filename) {
            return Ok(format);
        }
        if let Some(format) = format_of_file_name(ARCHIVAL_DESCRIPTION_FORMATS, &filename) {
            return Ok(format);
        }
        if let Some(format) = format_of_file_name(PDF_AND_PRINT_FORMATS, &filename) {
            return Ok(format);
        }
        if let Some(format) = format_of_file_name(LIBRARY_RECORD_FORMATS, &filename) {
            return Ok(format);
        }
        if let Some(format) = format_of_file_name(CITY_MODEL_FORMATS, &filename) {
            return Ok(format);
        }

        if let Some(format) = format_of_file_name(COMPOUND_ENDING_FORMATS, &filename) {
            return Ok(format);
        }
        if let Some(format) = format_of_file_name(GATED_READER_FORMATS, &filename) {
            return Ok(format);
        }

        let extension = path
            .extension()
            .and_then(|value| value.to_str())
            .map(str::to_ascii_lowercase);

        if crate::document::plaintext::is_plain_text_name(
            &filename,
            extension.as_deref().unwrap_or(""),
        ) {
            return Ok(Self::Text);
        }

        if let Some(ref ext) = extension {
            match ext.as_str() {
                // `.dot` is also Graphviz; identify an OLE Word template by
                // its WordDocument stream before falling back to Graphviz.
                "dot" => {
                    return Ok(
                        if crate::document::legacy_doc::looks_like_legacy_doc(path) {
                            Self::Doc
                        } else {
                            Self::Dot
                        },
                    );
                }
                "yaml" | "yml" => {
                    let prefix = read_format_prefix(path)?;
                    return Ok(sniff_prefix(YAML_FILE_SNIFFERS, &prefix).unwrap_or(Self::Yaml));
                }
                "vsd" => {
                    if crate::document::legacy_visio::looks_like_legacy_visio(path) {
                        return Ok(Self::Vsd);
                    }
                    return Err(Error::InvalidInput(
                        "VSD input is not a legacy Visio Compound File Binary document".into(),
                    ));
                }
                "xml" => {
                    let prefix = read_format_prefix(path)?;
                    let filename = path
                        .file_name()
                        .and_then(|name| name.to_str())
                        .map(str::to_ascii_lowercase)
                        .unwrap_or_default();
                    if filename.ends_with(".reqif.xml") {
                        return Ok(Self::Reqif);
                    }
                    if let Some(format) = sniff_xml_root(&prefix) {
                        return Ok(format);
                    }
                    return Self::detect_from_content(path);
                }
                // A StarOffice Calc template is a ZIP package, which the
                // prefix checks of `EXTENSION_CONTENT_RULES` cannot open;
                // any other `.stc` file is a Gerber solder-paste layer.
                "stc" => {
                    return Ok(
                        if crate::document::ods::looks_like_legacy_calc_archive(path) {
                            Self::Ods
                        } else {
                            Self::Gerber
                        },
                    );
                }
                // A Part 21 file is an SFC drawing, an SXF drawing or a STEP
                // model by what it declares. The checks read the file and
                // can fail, so they are not prefix checks of
                // `EXTENSION_CONTENT_RULES`.
                "step" | "stp" | "p21" | "stpnc" => {
                    return Ok(if crate::cad::sxf::declares_sfc(path)? {
                        Self::Sfc
                    } else if crate::cad::sxf::declares_draughting(path)? {
                        Self::Sxf
                    } else {
                        Self::Step
                    });
                }
                // Do not let a stored ZIP member's Part 21 header trigger the
                // bare STEP/SXF fallback. An extension alone is not a ZIP.
                "p2z" | "sfz" if read_format_prefix(path)?.starts_with(b"PK\x03\x04") => {
                    let (package, drawing) = if ext == "p2z" {
                        ("P2Z", "p21")
                    } else {
                        ("SFZ", "sfc")
                    };
                    return Err(Error::Unsupported(format!(
                        "SXF {package} archives are not supported ({}); unzip a trusted copy locally, keep any SAF and raster files, and pass the .{drawing} drawing for a partial preview only",
                        path.display()
                    )));
                }
                "dcm" | "dicom" => {
                    let prefix = read_format_prefix(path)?;
                    return Ok(dicom_format_of_prefix(&prefix).unwrap_or(Self::Dicom));
                }
                // `.odf` is LibreOffice Math's own extension, but its package
                // carries META-INF/manifest.xml like an OMEX archive does.
                // Only the formula mimetype makes it a formula; anything else
                // falls through to content sniffing, as before.
                "odf" if crate::document::odf_formula::looks_like_package(path) => {
                    return Ok(Self::OdfFormula);
                }
                "json" => {
                    let prefix = read_format_prefix(path)?;
                    return Ok(sniff_prefix(JSON_FILE_SNIFFERS, &prefix)
                        .or_else(|| sniff_prefix(JSON_DIAGRAM_SNIFFERS, &prefix))
                        .unwrap_or(Self::Json));
                }
                _ => {
                    if let Some(format) = format_of_extension(ext) {
                        return Ok(format);
                    }
                    if let Some(format) = format_of_extension_and_content(ext, path)? {
                        return Ok(format);
                    }
                }
            }
        }

        // Content-based sniffing fallback when extension is missing, unknown, or generic
        unnamed(path)
    }

    /// The format the file name, its endings or its extension give `path`,
    /// or `None` when [`SourceFormat::detect`] would go on to sniff the
    /// content. Registered external formats are looked up in between.
    #[cfg(feature = "format-plugins")]
    pub(crate) fn detect_by_name(path: &Path) -> Result<Option<Self>> {
        let mut undecided = false;
        let format = Self::detect_then(path, &mut |_| {
            undecided = true;
            // Never returned: `undecided` replaces it with `None`.
            Ok(Self::Text)
        })?;
        Ok((!undecided).then_some(format))
    }

    /// The content sniffing [`SourceFormat::detect`] ends with.
    #[cfg(feature = "format-plugins")]
    pub(crate) fn detect_by_content(path: &Path) -> Result<Self> {
        Self::detect_from_content(path)
    }

    fn detect_from_content(path: &Path) -> Result<Self> {
        if crate::document::hwpx::looks_like_hwpx_archive(path) {
            return Ok(Self::Hwpx);
        }
        if crate::document::bcf::looks_like_archive(path) {
            return Ok(Self::Bcfzip);
        }
        if crate::document::aasx::looks_like_archive(path) {
            return Ok(Self::Aasx);
        }
        if crate::document::idml::looks_like_archive(path) {
            return Ok(Self::Idml);
        }
        if crate::document::iwork::looks_like_archive(path) {
            return Ok(Self::Iwork);
        }
        if crate::document::threedxml::looks_like_archive(path) {
            return Ok(Self::ThreeDXml);
        }
        if crate::document::odf_formula::looks_like_package(path) {
            return Ok(Self::OdfFormula);
        }
        if let Some(format) = odf_package_format(path) {
            return Ok(format);
        }
        if crate::document::omex::looks_like_archive(path) {
            return Ok(Self::Omex);
        }
        if crate::document::xmind::looks_like_xmind_archive(path) {
            return Ok(Self::Xmind);
        }
        if crate::document::wacz::looks_like_archive(path) {
            return Ok(Self::Wacz);
        }
        let buf = read_format_prefix(path)?;

        if buf.trim_ascii_start().starts_with(b"{\\rtf") {
            return Ok(Self::Rtf);
        }
        if crate::document::hdf5::looks_like_file(path) {
            return Ok(Self::Hdf5);
        }
        if crate::document::dwg::looks_like_prefix(&buf) {
            return Ok(Self::Dwg);
        }
        if crate::document::rhino3dm::looks_like_prefix(&buf) {
            return Ok(Self::Rhino3dm);
        }
        if crate::document::jt::looks_like_prefix(&buf) {
            return Ok(Self::Jt);
        }
        if crate::document::access::looks_like_prefix(&buf) {
            return Ok(Self::Access);
        }
        if let Some(format) = sniff_xml_root(&buf) {
            return Ok(format);
        }
        if crate::document::openscad::looks_like_prefix(&buf) {
            return Ok(Self::OpenScad);
        }
        if crate::cad::amf::looks_like_prefix(&buf) {
            return Ok(Self::Amf);
        }
        if crate::document::plmxml::looks_like_prefix(&buf) {
            return Ok(Self::PlmXml);
        }
        if crate::document::stepxml::looks_like_prefix(&buf) {
            return Ok(Self::StepXml);
        }
        if crate::document::qif::looks_like_prefix(&buf) {
            return Ok(Self::Qif);
        }
        if crate::document::b2mml::looks_like_prefix(&buf) {
            return Ok(Self::B2mml);
        }
        if crate::document::jdf::looks_like_prefix(&buf) {
            return Ok(if crate::document::jdf::looks_like_xjdf_prefix(&buf) {
                Self::Xjdf
            } else {
                Self::Jdf
            });
        }
        if let Some(format) = sniff_content(SCIENCE_FILE_SNIFFERS, &buf, path) {
            return Ok(format);
        }

        if let Some(format) = crate::document::molfile::looks_like_prefix(&buf) {
            return Ok(format);
        }

        if crate::cad::collada::looks_like_prefix(&buf) {
            return Ok(Self::Collada);
        }
        if crate::cad::x3d::looks_like_prefix(&buf) {
            return Ok(Self::X3d);
        }
        if crate::cad::vrml::looks_like_prefix(&buf) {
            return Ok(Self::Vrml);
        }

        if let Some(format) = sniff_content(DATA_DOCUMENT_SNIFFERS, &buf, path) {
            return Ok(format);
        }

        if buf.starts_with(b"\x1f\x8b")
            && let Ok(file) = std::fs::File::open(path)
        {
            let mut decoder = flate2::read::MultiGzDecoder::new(file);
            let mut prefix = Vec::with_capacity(FORMAT_SNIFF_BYTES as usize);
            if std::io::Read::take(&mut decoder, FORMAT_SNIFF_BYTES)
                .read_to_end(&mut prefix)
                .is_ok()
            {
                let text = String::from_utf8_lossy(&prefix);
                let trimmed = text.trim_start();
                if trimmed.starts_with("<svg")
                    || (trimmed.starts_with("<?xml") && trimmed.contains("<svg"))
                {
                    return Ok(Self::Svg);
                }
            }
        }

        if buf.starts_with(b"%PDF-") {
            return Ok(Self::Pdf);
        }
        if crate::document::fdf::looks_like_prefix(&buf) {
            return Ok(Self::Fdf);
        }
        if crate::document::xfdf::looks_like_prefix(&buf) {
            return Ok(Self::Xfdf);
        }
        if crate::document::landxml::looks_like_prefix(&buf) {
            return Ok(Self::LandXml);
        }
        if crate::document::mathml::looks_like_prefix(&buf) {
            return Ok(Self::Mathml);
        }
        if crate::document::xmp::looks_like_prefix(&buf) {
            return Ok(Self::Xmp);
        }
        if crate::document::xdp::looks_like_prefix(&buf) {
            return Ok(Self::Xdp);
        }
        if crate::document::spreadsheetml::looks_like_prefix(&buf) {
            return Ok(Self::Spreadsheetml);
        }
        if buf.starts_with(b"glTF") {
            return Ok(Self::Gltf);
        }
        if buf.starts_with(b"LASF") {
            return Ok(Self::Las);
        }
        if let Some(format) = dicom_format_of_prefix(&buf) {
            return Ok(format);
        }
        if crate::geospatial::shapefile::looks_like_shapefile_prefix(&buf) {
            return Ok(Self::Shapefile);
        }
        if crate::geospatial::dbase::looks_like_prefix(&buf) {
            return Ok(Self::Dbf);
        }
        if crate::geospatial::ascii_grid::looks_like_prefix(&buf) {
            return Ok(Self::EsriAsciiGrid);
        }
        if crate::cad::ltspice::looks_like_prefix(&buf) {
            return Ok(Self::LtspiceAsc);
        }
        if crate::cad::simulation::looks_like_cdb_prefix(&buf) {
            return Ok(Self::Cdb);
        }
        if crate::cad::simulation::looks_like_su2_prefix(&buf) {
            return Ok(Self::Su2);
        }
        if crate::cad::simulation::looks_like_tecplot_prefix(&buf) {
            return Ok(Self::Tecplot);
        }
        if crate::cad::simulation::looks_like_ensight_prefix(&buf) {
            return Ok(Self::Ensight);
        }
        if crate::cad::simulation::looks_like_plot3d_prefix(&buf) {
            return Ok(Self::Plot3d);
        }
        if buf.starts_with(crate::cad::dxf::binary::BINARY_DXF_SENTINEL) {
            return Ok(Self::Dxf);
        }
        if buf.starts_with(b"II*\0")
            || buf.starts_with(b"MM\0*")
            || buf.starts_with(b"II+\0\x08\0\0\0")
            || buf.starts_with(b"MM\0+\0\x08\0\0")
        {
            return Ok(Self::Tiff);
        }
        if crate::jpeg2000::looks_like_prefix(&buf) {
            return Ok(Self::Jpeg2000);
        }
        if crate::vectorize::is_pnm(&buf) {
            return Ok(Self::Raster);
        }
        if buf.starts_with(b"\x89PNG\r\n\x1a\n")
            || buf.starts_with(b"\xff\xd8\xff")
            || buf.starts_with(b"BM")
            || crate::vectorize::is_gif(&buf)
            || crate::vectorize::is_webp(&buf)
        {
            return Ok(Self::Raster);
        }
        if buf.starts_with(b"PK\x03\x04") {
            match crate::ooxml::ZipPackage::from_reader_with_limits(
                std::io::BufReader::new(std::fs::File::open(path)?),
                ZIP_SNIFF_LIMITS,
            ) {
                Ok(mut package) => {
                    let has_xps = package
                        .read_optional("_rels/.rels")
                        .ok()
                        .flatten()
                        .is_some_and(|bytes| {
                            String::from_utf8_lossy(&bytes)
                                .to_ascii_lowercase()
                                .contains("fixedrepresentation")
                        });
                    if has_xps {
                        return Ok(Self::Xps);
                    }
                    if let Some(format) = package
                        .entries()
                        .ok()
                        .and_then(|entries| sniff_zip_entries(&entries))
                    {
                        return Ok(format);
                    }
                }
                // Too many entries is reported; anything else is not a ZIP
                // package and the file is sniffed further.
                Err(error @ Error::LimitExceeded(_)) => return Err(error),
                Err(_) => {}
            }
        }
        if crate::cad::ifc::looks_like_ifc_prefix(&buf) {
            return Ok(Self::Ifc);
        }
        if buf.starts_with(b"ISO-10303-21;") || buf.windows(13).any(|w| w == b"ISO-10303-21;") {
            return Ok(if crate::cad::sxf::declares_sfc(path)? {
                Self::Sfc
            } else if crate::cad::sxf::declares_draughting(path)? {
                Self::Sxf
            } else {
                Self::Step
            });
        }
        if crate::cad::kicad::looks_like_prefix(&buf) {
            return Ok(Self::KicadPcb);
        }
        if crate::cad::kicad_sch_modern::looks_like_prefix(&buf) {
            return Ok(Self::KicadSch);
        }
        if crate::cad::kicad_sch::looks_like_prefix(&buf) {
            return Ok(Self::KicadSchLegacy);
        }
        if crate::cad::eagle::looks_like_prefix(&buf) {
            return Ok(Self::EagleSch);
        }
        if buf.starts_with(b"0\nSECTION")
            || buf.starts_with(b"  0\r\nSECTION")
            || buf.starts_with(b"  0\nSECTION")
            || buf.starts_with(b"0\r\nSECTION")
        {
            return Ok(Self::Dxf);
        }
        if buf.starts_with(b"%FSLA") || buf.starts_with(b"%MO") || buf.starts_with(b"G04") {
            return Ok(Self::Gerber);
        }
        if buf.starts_with(b"IN;")
            || buf.starts_with(b"SP")
            || buf.starts_with(b"PU")
            || buf.starts_with(b"PD")
        {
            return Ok(Self::Hpgl);
        }
        if buf.starts_with(b"M48") || buf.starts_with(b"T01") || buf.starts_with(b"FMAT,2") {
            return Ok(Self::Excellon);
        }
        if buf.starts_with(b"G0 ")
            || buf.starts_with(b"G1 ")
            || buf.starts_with(b"G21")
            || buf.starts_with(b"G90")
            || buf.starts_with(b"(Generated")
            || buf.starts_with(b";Generated")
        {
            return Ok(Self::Gcode);
        }
        if buf.starts_with(b"solid ") {
            return Ok(Self::Stl);
        }
        if buf.starts_with(b"ply\n") || buf.starts_with(b"ply\r\n") {
            return Ok(Self::Ply);
        }
        if crate::cad::pcd::looks_like_pcd_prefix(&buf) {
            return Ok(Self::Pcd);
        }
        if crate::cad::ptx::looks_like_prefix(&buf) {
            return Ok(Self::Ptx);
        }
        if crate::cad::pts::looks_like_prefix(&buf) {
            return Ok(Self::Pts);
        }
        if crate::cad::e57::looks_like_prefix(&buf) {
            return Ok(Self::E57);
        }
        if crate::cad::xyz::looks_like_prefix(&buf) {
            return Ok(Self::Xyz);
        }
        if buf.starts_with(b"$MeshFormat")
            || buf.starts_with(b"# vtk DataFile Version")
            || buf.starts_with(b"<VTKFile")
        {
            return Ok(Self::Simulation);
        }
        if crate::cad::simulation::looks_like_unv_prefix(&buf) {
            return Ok(Self::Unv);
        }
        if crate::document::op2::looks_like_prefix(&buf) {
            return Ok(Self::Op2);
        }
        if buf
            .windows(8)
            .any(|w| w == b"S      1" || w == b"S0000001" || w == b"S       1")
        {
            return Ok(Self::Iges);
        }
        // EMF (Enhanced Metafile): 0x00000001 at 0..4 and " EMF" (0x464D4520) at 40..44
        if buf.len() >= 44 && buf[0..4] == [0x01, 0x00, 0x00, 0x00] && &buf[40..44] == b" EMF" {
            return Ok(Self::Emf);
        }
        // WMF (Aldus Placeable Metafile header key 0x9AC6CDD7 or standard WMF header)
        if (buf.len() >= 4 && buf[0..4] == [0xD7, 0xCD, 0xC6, 0x9A])
            || (buf.len() >= 10
                && (buf[0..4] == [0x01, 0x00, 0x09, 0x00] || buf[0..4] == [0x02, 0x00, 0x09, 0x00])
                && (buf[6..10] == [0x00, 0x03, 0x00, 0x00]
                    || buf[6..10] == [0x00, 0x01, 0x00, 0x00]))
        {
            return Ok(Self::Emf);
        }

        // Text heuristics
        let text = String::from_utf8_lossy(&buf);
        let trimmed = text.trim();
        if crate::cad::opencrg::looks_like_prefix(&buf) {
            return Ok(Self::OpenCrg);
        }
        if looks_like_legacy_visio_xml(trimmed) {
            return Ok(Self::Visio);
        }
        if crate::document::ttml::looks_like_ttml_prefix(&buf) {
            return Ok(Self::Ttml);
        }
        if crate::document::xliff::looks_like_xliff_prefix(&buf) {
            return Ok(Self::Xliff);
        }
        if looks_like_vcalendar(&buf) {
            return Ok(Self::Vcalendar);
        }
        if let Some(format) = sniff_content(GEO_AND_FEED_SNIFFERS, &buf, path) {
            return Ok(format);
        }
        if looks_like_ical(&buf) {
            return Ok(Self::Ical);
        }
        if let Some(format) = sniff_content(PUBLISHING_SNIFFERS, &buf, path) {
            return Ok(format);
        }
        if crate::document::legacy_visio::looks_like_legacy_visio(path) {
            return Ok(Self::Vsd);
        }
        if crate::document::legacy_doc::looks_like_legacy_doc(path) {
            return Ok(Self::Doc);
        }
        if crate::document::legacy_ppt::looks_like_legacy_ppt(path) {
            return Ok(Self::Ppt);
        }
        if crate::document::msg::looks_like_msg_file(path) {
            return Ok(Self::Msg);
        }
        if crate::document::mbox::looks_like_mbox_prefix(&buf) {
            return Ok(Self::Mbox);
        }
        if looks_like_mhtml(&buf) {
            return Ok(Self::Mhtml);
        }
        if crate::document::emlx::looks_like_emlx_prefix(&buf) {
            return Ok(Self::Emlx);
        }
        if looks_like_eml(&buf) {
            return Ok(Self::Eml);
        }
        if looks_like_jupyter_notebook(&buf) {
            return Ok(Self::Jupyter);
        }
        if looks_like_medit_mesh(&buf) {
            return Ok(Self::Medit);
        }
        if looks_like_medit_binary(&buf) {
            return Ok(Self::Medit);
        }
        if looks_like_off_mesh(&buf) {
            return Ok(Self::Off);
        }
        if looks_like_lsdyna_keyword(&buf) {
            return Ok(Self::LsDyna);
        }
        if crate::document::rst::looks_like_rst_prefix(&buf) {
            return Ok(Self::Rst);
        }
        if crate::document::orgmode::looks_like_org_prefix(&buf) {
            return Ok(Self::Org);
        }
        if crate::document::po::looks_like_po_prefix(&buf) {
            return Ok(Self::Po);
        }
        if crate::document::bib::looks_like_bibtex_prefix(&buf) {
            return Ok(Self::Bib);
        }
        if let Some(kind) = crate::document::subtitle::looks_like_subtitle_prefix(&buf) {
            return Ok(match kind {
                crate::document::subtitle::SubtitleKind::Srt => Self::Srt,
                crate::document::subtitle::SubtitleKind::Vtt => Self::Vtt,
                crate::document::subtitle::SubtitleKind::Ass => Self::Ass,
            });
        }
        if looks_like_nastran_bdf(&buf) {
            return Ok(Self::Nastran);
        }
        if looks_like_abaqus_inp(&buf) {
            return Ok(Self::Abaqus);
        }
        if trimmed.contains("<mxfile")
            || trimmed.contains("<mxGraphModel")
            || trimmed.contains("<diagram")
        {
            return Ok(Self::Drawio);
        }
        if crate::geospatial::xml_tree::looks_like_root(&buf, b"mxlibrary", None)
            || crate::geospatial::xml_tree::looks_like_root(&buf, b"shapes", None)
        {
            return Ok(Self::Drawio);
        }
        if (trimmed.starts_with("<?xml") && (trimmed.contains("<svg") || trimmed.contains("<SVG")))
            || trimmed.starts_with("<svg")
            || trimmed.starts_with("<SVG")
        {
            return Ok(Self::Svg);
        }
        if trimmed.contains("<!DOCTYPE html") || trimmed.contains("<html") {
            return Ok(Self::Html);
        }
        if crate::document::xml::looks_like_xml_prefix(&buf) {
            if crate::cad::opendrive::looks_like_prefix(&buf) {
                return Ok(Self::OpenDrive);
            }
            if crate::cad::openscenario::looks_like_prefix(&buf) {
                return Ok(Self::OpenScenario);
            }
            if crate::document::citygml::looks_like_prefix(&buf) {
                return Ok(Self::CityGml);
            }
            if crate::document::wsdl::looks_like_prefix(&buf) {
                return Ok(Self::Wsdl);
            }
            if crate::document::opml::looks_like_prefix(&buf) {
                return Ok(Self::Opml);
            }
            if crate::document::plist::looks_like_prefix(&buf) {
                return Ok(Self::Plist);
            }
            if crate::document::cyclonedx::looks_like_xml_prefix(&buf) {
                return Ok(Self::CycloneDx);
            }
            if crate::document::junit::looks_like_prefix(&buf) {
                return Ok(Self::Junit);
            }
            if crate::document::coverage::looks_like_prefix(&buf) {
                return Ok(Self::Coverage);
            }
            return Ok(Self::Xml);
        }
        if let Some(format) = sniff_content(YAML_DOCUMENT_SNIFFERS, &buf, path) {
            return Ok(format);
        }
        if trimmed.contains("@startuml") {
            return Ok(Self::PlantUml);
        }
        if trimmed.starts_with("digraph")
            || trimmed.starts_with("strict digraph")
            || trimmed.starts_with("strict graph")
            || trimmed.starts_with("graph ")
        {
            return Ok(Self::Dot);
        }
        if trimmed.starts_with("sequenceDiagram")
            || trimmed.starts_with("flowchart")
            || trimmed.starts_with("graph TD")
            || trimmed.starts_with("graph LR")
            || trimmed.starts_with("classDiagram")
            || trimmed.starts_with("stateDiagram")
            || trimmed.starts_with("erDiagram")
            || trimmed.starts_with("gantt")
            || trimmed.starts_with("pie")
        {
            return Ok(Self::Mermaid);
        }
        if trimmed.starts_with("\\documentclass")
            || trimmed.starts_with("\\begin{equation}")
            || trimmed.starts_with("$$")
        {
            return Ok(Self::Tex);
        }
        if let Some(format) = sniff_content(JSON_RECORD_SNIFFERS, &buf, path) {
            return Ok(format);
        }
        if crate::document::json::looks_like_json_prefix(&buf) {
            return Ok(sniff_prefix(JSON_DIAGRAM_SNIFFERS, &buf).unwrap_or(Self::Json));
        }
        if crate::document::lcov::looks_like_prefix(&buf) {
            return Ok(Self::Lcov);
        }
        if trimmed.starts_with("= ") || trimmed.starts_with("== ") {
            return Ok(Self::Asciidoc);
        }
        if trimmed.starts_with("# ")
            || trimmed.contains("\n## ")
            || trimmed.contains("\n| ---")
            || (trimmed.starts_with('|') && trimmed.contains(" | ") && trimmed.contains("\n|"))
        {
            return Ok(Self::Markdown);
        }
        if trimmed.contains("->")
            && (trimmed.contains(": {")
                || trimmed.contains("shape:")
                || trimmed.contains("direction:"))
        {
            return Ok(Self::D2);
        }
        if (trimmed.starts_with("v ") || trimmed.starts_with("#"))
            && (trimmed.contains("\nv ") || trimmed.contains("\r\nv "))
            && (trimmed.contains("\nf ") || trimmed.contains("\r\nf ") || trimmed.contains("\nl "))
        {
            return Ok(Self::Obj);
        }
        let sample_lines: Vec<&str> = trimmed
            .lines()
            .filter(|l| !l.trim().is_empty())
            .take(10)
            .collect();
        if sample_lines.len() >= 2 {
            let comma_count = sample_lines[0].matches(',').count();
            if comma_count >= 1
                && sample_lines
                    .iter()
                    .all(|l| l.matches(',').count() == comma_count)
            {
                return Ok(Self::Csv);
            }
            let tab_count = sample_lines[0].matches('\t').count();
            if tab_count >= 1
                && sample_lines
                    .iter()
                    .all(|l| l.matches('\t').count() == tab_count)
            {
                return Ok(Self::Csv);
            }
        }

        let ext_info = path
            .extension()
            .and_then(|v| v.to_str())
            .map(|s| format!(".{s}"))
            .unwrap_or_else(|| "no extension".into());
        Err(Error::Unsupported(format!(
            "cannot determine format for {} ({ext_info}); specify a recognized file extension or document header",
            path.display()
        )))
    }
}

pub(crate) fn looks_like_geojson(bytes: &[u8]) -> bool {
    let text = String::from_utf8_lossy(bytes);
    let text = text.trim_start_matches('\u{feff}').trim_start();
    if !text.starts_with('{') {
        return false;
    }
    let has_coordinates = text.contains("\"coordinates\"");
    let has_geometry_type = [
        "\"Point\"",
        "\"MultiPoint\"",
        "\"LineString\"",
        "\"MultiLineString\"",
        "\"Polygon\"",
        "\"MultiPolygon\"",
        "\"GeometryCollection\"",
    ]
    .iter()
    .any(|kind| text.contains(kind));
    (text.contains("\"FeatureCollection\"") && text.contains("\"features\""))
        || (text.contains("\"Feature\"") && text.contains("\"geometry\""))
        || (has_coordinates && has_geometry_type)
}

/// JSON that carries a chart's series, labels and chart type.
fn looks_like_chart_json(prefix: &[u8]) -> bool {
    let text = String::from_utf8_lossy(prefix);
    text.contains("\"series\"")
        && text.contains("\"labels\"")
        && [
            "\"bar\"",
            "\"line\"",
            "\"pie\"",
            "\"doughnut\"",
            "\"area\"",
            "\"scatter\"",
        ]
        .iter()
        .any(|kind| text.contains(kind))
}

/// JSON that names Excalidraw, or carries its elements with an app state or
/// embedded files.
fn looks_like_excalidraw_json(prefix: &[u8]) -> bool {
    let text = String::from_utf8_lossy(prefix);
    (text.contains("\"type\"") && text.contains("\"excalidraw\""))
        || (text.contains("\"elements\"")
            && (text.contains("\"appState\"") || text.contains("\"files\"")))
}

/// Whether a ZIP entry, by its name and whether it is a folder, marks a
/// package format.
type ZipEntryMarker = (fn(&str, bool) -> bool, SourceFormat);

/// Entry names that mark a ZIP package, in the order they win.
///
/// Every entry is matched against the first marker it fits, and the
/// package is the earliest format any entry marked: a DOCX that also
/// carries an `.fb2` attachment stays a DOCX.
const ZIP_ENTRY_MARKERS: &[ZipEntryMarker] = &[
    (|name, _| name == "word/document.xml", SourceFormat::Docx),
    (|name, _| name == "ppt/presentation.xml", SourceFormat::Pptx),
    (|name, _| name == "xl/workbook.xml", SourceFormat::Xlsx),
    (|name, _| name == "xl/workbook.bin", SourceFormat::Xlsb),
    (|name, _| name == "visio/document.xml", SourceFormat::Visio),
    (
        |name, is_dir| !is_dir && name.to_ascii_lowercase().ends_with(".fb2"),
        SourceFormat::Fb2,
    ),
    (
        |name, _| name.starts_with("3D/") && name.ends_with(".model"),
        SourceFormat::ThreeMf,
    ),
    (
        |name, _| name == "META-INF/container.xml",
        SourceFormat::Epub,
    ),
    (
        |name, is_dir| !is_dir && name.to_ascii_lowercase().ends_with(".kml"),
        SourceFormat::Kmz,
    ),
    (
        |name, is_dir| {
            !is_dir
                && !name.contains('/')
                && !name.contains('\\')
                && name.to_ascii_lowercase().ends_with(".ifc")
        },
        SourceFormat::IfcZip,
    ),
];

/// Limits for sniffing a ZIP file: the package-wide entry count, and 1 MiB
/// for the one part read (`_rels/.rels`, to spot XPS).
const ZIP_SNIFF_LIMITS: crate::ooxml::ZipLimits = crate::ooxml::ZipLimits::per_entry(1024 * 1024);

/// The package format the entries of a ZIP package mark, looking at the
/// first 10,000 entries.
fn sniff_zip_entries(entries: &[crate::ooxml::ZipEntryInfo]) -> Option<SourceFormat> {
    let mut marked = [false; ZIP_ENTRY_MARKERS.len()];
    for entry in entries.iter().take(10_000) {
        if let Some(marker) = ZIP_ENTRY_MARKERS
            .iter()
            .position(|(matches, _)| matches(&entry.name, entry.is_dir))
        {
            marked[marker] = true;
        }
    }
    ZIP_ENTRY_MARKERS
        .iter()
        .zip(marked)
        .find(|&(_, marked)| marked)
        .map(|(&(_, format), _)| format)
}

/// The DICOM format a file prefix holds, if it carries the `DICM` marker.
///
/// With the `dicom` feature the file meta group tells a DICOMDIR and a
/// structured report apart from other DICOM objects; without it every
/// DICOM file is reported as plain DICOM, which is enough to say that the
/// build leaves the format out.
fn dicom_format_of_prefix(prefix: &[u8]) -> Option<SourceFormat> {
    if prefix.get(128..132) != Some(b"DICM") {
        return None;
    }
    #[cfg(all(feature = "dicom", not(target_arch = "wasm32")))]
    {
        if crate::document::dicom::looks_like_dicomdir_prefix(prefix) {
            return Some(SourceFormat::DicomDir);
        }
        if crate::document::dicom::looks_like_dicom_sr_prefix(prefix) {
            return Some(SourceFormat::DicomSr);
        }
    }
    Some(SourceFormat::Dicom)
}

/// The header every SQLite 3 database file starts with.
#[cfg(not(target_arch = "wasm32"))]
const SQLITE_HEADER: &[u8] = b"SQLite format 3\0";

/// Whether a file prefix starts with the SQLite 3 database header.
///
/// Kept beside the other content checks rather than in the SQLite reader so
/// that a build without the `sqlite` feature still recognises the format.
#[cfg(not(target_arch = "wasm32"))]
fn looks_like_sqlite_prefix(bytes: &[u8]) -> bool {
    bytes.starts_with(SQLITE_HEADER)
}

/// Whether a file prefix is a SQLite database whose application id marks it
/// as a GeoPackage.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn looks_like_geopackage_prefix(bytes: &[u8]) -> bool {
    bytes.len() >= 72
        && looks_like_sqlite_prefix(bytes)
        && matches!(&bytes[68..72], b"GPKG" | b"GP10" | b"GP11")
}

/// Converts one source file into pages, returning its warnings.
type ConvertFn = fn(&Path, &ConvertOptions, &mut dyn PageConsumer) -> Result<Vec<String>>;

/// What the crate knows about one source format, in one place: the file
/// names that select it, the name reports and errors show, and the
/// converter that reads it.
///
/// Every format has exactly one descriptor, in one of the family tables
/// collected in [`FORMAT_FAMILIES`] (#560): the `Display` implementation and
/// the converter dispatch look the format up there, and a test checks that
/// no [`SourceFormat`] is left out. What stays in [`SourceFormat::detect`]
/// is the order of the file-name checks and the few extensions whose format
/// the content of the file decides.
pub(crate) struct FormatSpec {
    pub(crate) format: SourceFormat,
    /// The name shown in reports and error messages.
    pub(crate) name: &'static str,
    /// Lower-case whole file names, such as `compose.yaml`, that select the
    /// format. They are tried together with the endings.
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    pub(crate) file_names: &'static [&'static str],
    /// Lower-case endings of the file name that select the format. They are
    /// tried in the order of the family's table, at the family's place
    /// among the file-name checks of [`SourceFormat::detect`].
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    pub(crate) suffixes: &'static [&'static str],
    /// Lower-case extensions, without the dot, that select the format once
    /// no file-name ending has.
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    pub(crate) extensions: &'static [&'static str],
    /// The converter. A converter that reads several formats and takes the
    /// one to read as an argument is wrapped in a closure that passes it.
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    pub(crate) convert: ConvertFn,
}

/// JSON records and schemas named by a file-name ending such as
/// `.csl.json` or `.otlp.json`: citations, patches, feeds, IIIF manifests,
/// events, FHIR resources, Avro schemas, telemetry, event logs and JSON:API.
///
/// Their endings are tried in this order, after the coverage and OpenFOAM
/// names and before SARIF. A file named only `.json` is sniffed by its
/// content instead ([`JSON_FILE_SNIFFERS`]).
const JSON_RECORD_FORMATS: &[FormatSpec] = &[
    FormatSpec {
        format: SourceFormat::CslJson,
        name: "CSL-JSON",
        file_names: &[],
        suffixes: &[".csl.json", ".csl-json", ".cite.json"],
        extensions: &[],
        convert: crate::document::csl_json::convert,
    },
    FormatSpec {
        format: SourceFormat::JsonPatch,
        name: "JSONPATCH",
        file_names: &[],
        suffixes: &[".jsonpatch", ".json-patch", ".patch.json"],
        extensions: &[],
        convert: crate::document::jsonpatch::convert,
    },
    FormatSpec {
        format: SourceFormat::JsonMergePatch,
        name: "JSONMERGEPATCH",
        file_names: &[],
        suffixes: &[".mergepatch", ".json-merge-patch", ".merge-patch.json"],
        extensions: &[],
        convert: crate::document::jsonmergepatch::convert,
    },
    FormatSpec {
        format: SourceFormat::JsonFeed,
        name: "JSONFEED",
        file_names: &[],
        suffixes: &[".jsonfeed", ".json-feed", ".feed.json"],
        extensions: &[],
        convert: crate::document::jsonfeed::convert,
    },
    FormatSpec {
        format: SourceFormat::Iiif,
        name: "IIIF",
        file_names: &[],
        suffixes: &[".iiif.json", ".iiif-manifest.json", ".manifest.json"],
        extensions: &["iiif"],
        convert: crate::document::iiif::convert,
    },
    FormatSpec {
        format: SourceFormat::CloudEvents,
        name: "CLOUDEVENTS",
        file_names: &[],
        suffixes: &[
            ".cloudevent.json",
            ".cloud-event.json",
            ".cloudevents.json",
            ".ce.json",
            ".cloudevent",
            ".cloudevents",
        ],
        extensions: &[],
        convert: crate::document::cloudevents::convert,
    },
    FormatSpec {
        format: SourceFormat::FhirJson,
        name: "FHIR-JSON",
        file_names: &[],
        suffixes: &[
            ".fhir.json",
            ".fhirjson",
            ".fhir",
            ".bundle.fhir.json",
            ".fhir-bundle.json",
        ],
        extensions: &[],
        convert: crate::document::fhir::convert,
    },
    FormatSpec {
        format: SourceFormat::Avro,
        name: "AVRO",
        file_names: &[],
        suffixes: &[".avsc", ".avpr", ".avro.json", ".avro-schema.json"],
        extensions: &[],
        convert: crate::document::avro::convert,
    },
    FormatSpec {
        format: SourceFormat::OtlpJson,
        name: "OTLP-JSON",
        file_names: &[],
        suffixes: &[
            ".otlp.json",
            ".otlp-json",
            ".otel.json",
            ".otlp.trace.json",
            ".otlp.metrics.json",
            ".otlp.logs.json",
        ],
        extensions: &[],
        convert: crate::document::otlp::convert,
    },
    FormatSpec {
        format: SourceFormat::OcelJson,
        name: "OCEL-JSON",
        file_names: &[],
        suffixes: &[".jsonocel", ".ocel.json", ".ocel-json"],
        extensions: &[],
        convert: crate::document::ocel::convert,
    },
    FormatSpec {
        format: SourceFormat::JsonApi,
        name: "JSON-API",
        file_names: &[],
        suffixes: &[".jsonapi", ".json-api.json", ".jsonapi.json"],
        extensions: &[],
        convert: crate::document::jsonapi::convert,
    },
];

/// Library records of the Library of Congress standards: ALTO page text,
/// METS packages, MARC 21 records in XML and in ISO 2709 binary, and MODS
/// descriptions.
///
/// Their endings are tried in this order, after the XFDF names and before
/// the city models. Each extension is also one of the format's endings, so the
/// endings always decide first; the extensions record which names the
/// extension lookup in [`SourceFormat::detect`] would give the format.
const LIBRARY_RECORD_FORMATS: &[FormatSpec] = &[
    FormatSpec {
        format: SourceFormat::Alto,
        name: "ALTO",
        file_names: &[],
        suffixes: &[".alto", ".alto.xml"],
        extensions: &["alto"],
        convert: crate::document::alto::convert,
    },
    FormatSpec {
        format: SourceFormat::Mets,
        name: "METS",
        file_names: &[],
        suffixes: &[".mets", ".mets.xml"],
        extensions: &["mets"],
        convert: crate::document::mets::convert,
    },
    FormatSpec {
        format: SourceFormat::Marcxml,
        name: "MARCXML",
        file_names: &[],
        suffixes: &[".marcxml", ".marc.xml"],
        extensions: &["marcxml"],
        convert: crate::document::marcxml::convert,
    },
    FormatSpec {
        format: SourceFormat::Mods,
        name: "MODS",
        file_names: &[],
        suffixes: &[".mods", ".mods.xml"],
        extensions: &["mods"],
        convert: crate::document::mods::convert,
    },
    FormatSpec {
        format: SourceFormat::Marc,
        name: "MARC21",
        file_names: &[],
        suffixes: &[".marc", ".iso2709"],
        extensions: &["marc", "iso2709"],
        convert: crate::document::marc::convert,
    },
];

/// ASAM OpenX driving-simulation files: OpenDRIVE road networks, OpenCRG
/// road surfaces, OpenSCENARIO scenarios and OpenLABEL annotations.
///
/// Their endings are tried in this order, after the TAXII names and before
/// WSDL. The extensions are looked up only once no file-name ending and no
/// other extension arm of [`SourceFormat::detect`] has decided. `.crg`,
/// `.opencrg` and `.openlabel` are also endings of the same format, so the
/// endings decide them first; `.xodr`, `.opendrive`, `.xosc` and
/// `.openscenario` are decided by the extension lookup.
const ASAM_OPENX_FORMATS: &[FormatSpec] = &[
    FormatSpec {
        format: SourceFormat::OpenDrive,
        name: "OPENDRIVE",
        file_names: &[],
        suffixes: &[".opendrive.xml", ".open-drive.xml"],
        extensions: &["xodr", "opendrive"],
        convert: crate::cad::opendrive::convert,
    },
    FormatSpec {
        format: SourceFormat::OpenCrg,
        name: "OPENCRG",
        file_names: &[],
        suffixes: &[".crg", ".opencrg"],
        extensions: &["crg", "opencrg"],
        convert: crate::cad::opencrg::convert,
    },
    FormatSpec {
        format: SourceFormat::OpenScenario,
        name: "OPENSCENARIO",
        file_names: &[],
        suffixes: &[".openscenario.xml", ".open-scenario.xml"],
        extensions: &["xosc", "openscenario"],
        convert: crate::cad::openscenario::convert,
    },
    FormatSpec {
        format: SourceFormat::OpenLabel,
        name: "OPENLABEL",
        file_names: &[],
        suffixes: &[".openlabel.json", ".openlabel", ".open-label.json"],
        extensions: &["openlabel"],
        convert: crate::document::openlabel::convert,
    },
];

/// Archival and scholarly descriptions in XML: PREMIS preservation
/// metadata, TEI texts, EAD finding aids, EAC-CPF authority records and
/// Dublin Core records.
///
/// Their endings are tried in this order, after the standards documents
/// ([`STANDARD_DOCUMENT_FORMATS`]) and before FDF. The extensions are looked up only once no file-name ending
/// and no other extension arm of [`SourceFormat::detect`] has decided.
/// `.premis`, `.tei`, `.ead`, `.eac` and `.eac-cpf` are also endings of the
/// same format, so the endings decide them first; `.dc`, `.dublin` and
/// `.dublincore` are decided by the extension lookup.
const ARCHIVAL_DESCRIPTION_FORMATS: &[FormatSpec] = &[
    FormatSpec {
        format: SourceFormat::Premis,
        name: "PREMIS",
        file_names: &[],
        suffixes: &[".premis", ".premis.xml"],
        extensions: &["premis"],
        convert: crate::document::premis::convert,
    },
    FormatSpec {
        format: SourceFormat::Tei,
        name: "TEI",
        file_names: &[],
        suffixes: &[".tei", ".tei.xml"],
        extensions: &["tei"],
        convert: crate::document::tei::convert,
    },
    FormatSpec {
        format: SourceFormat::Ead,
        name: "EAD",
        file_names: &[],
        suffixes: &[".ead", ".ead.xml"],
        extensions: &["ead"],
        convert: crate::document::ead::convert,
    },
    FormatSpec {
        format: SourceFormat::EacCpf,
        name: "EAC-CPF",
        file_names: &[],
        suffixes: &[".eac-cpf", ".eac-cpf.xml", ".eac"],
        extensions: &["eac", "eac-cpf"],
        convert: crate::document::eac_cpf::convert,
    },
    FormatSpec {
        format: SourceFormat::DublinCore,
        name: "DUBLIN-CORE",
        file_names: &[],
        suffixes: &[".dublin-core.xml", ".dublin.xml", ".dc.xml"],
        extensions: &["dc", "dublin", "dublincore"],
        convert: crate::document::dc::convert,
    },
];

/// W3C XML tooling files: XML Schema definitions, XSLT stylesheets, XSL-FO
/// formatting objects and XProc pipelines.
///
/// Their endings are tried in this order, after the BioPAX names and before
/// WADL. None of them has an extension of its own: the extension arms of
/// [`SourceFormat::detect`] never named them, and every one of their
/// extensions is already one of their endings.
const XML_TOOLING_FORMATS: &[FormatSpec] = &[
    FormatSpec {
        format: SourceFormat::Xsd,
        name: "XSD",
        file_names: &[],
        suffixes: &[".xsd", ".xsd.xml", ".schema.xsd"],
        extensions: &[],
        convert: crate::document::xsd::convert,
    },
    FormatSpec {
        format: SourceFormat::Xslt,
        name: "XSLT",
        file_names: &[],
        suffixes: &[".xsl", ".xslt", ".xsl.xml"],
        extensions: &[],
        convert: crate::document::xslt::convert,
    },
    FormatSpec {
        format: SourceFormat::XslFo,
        name: "XSL-FO",
        file_names: &[],
        suffixes: &[".fo", ".xslfo", ".xsl-fo.xml", ".fo.xml"],
        extensions: &[],
        convert: crate::document::xslfo::convert,
    },
    FormatSpec {
        format: SourceFormat::Xproc,
        name: "XPROC",
        file_names: &[],
        suffixes: &[".xpl", ".xproc", ".xproc.xml"],
        extensions: &[],
        convert: crate::document::xproc::convert,
    },
];

/// Web service descriptions and access policies in XML: WADL service
/// descriptions, OpenSearch description documents, SAML assertions and
/// metadata, and XACML policies.
///
/// Their endings are tried in this order, after the XML tooling names
/// ([`XML_TOOLING_FORMATS`]) and before the GitHub Actions workflows and
/// the JUnit names. None of them has an extension of its own: the
/// extension arms of [`SourceFormat::detect`] never named them, and every
/// one of their extensions is already one of their endings.
const WEB_SERVICE_FORMATS: &[FormatSpec] = &[
    FormatSpec {
        format: SourceFormat::Wadl,
        name: "WADL",
        file_names: &[],
        suffixes: &[".wadl", ".wadl.xml"],
        extensions: &[],
        convert: crate::document::wadl::convert,
    },
    FormatSpec {
        format: SourceFormat::OpenSearch,
        name: "OPENSEARCH",
        file_names: &[],
        suffixes: &[".osdd", ".opensearch", ".opensearchdescription.xml"],
        extensions: &[],
        convert: crate::document::opensearch::convert,
    },
    FormatSpec {
        format: SourceFormat::Saml,
        name: "SAML",
        file_names: &[],
        suffixes: &[".saml", ".saml.xml", ".saml-metadata.xml"],
        extensions: &[],
        convert: crate::document::saml::convert,
    },
    FormatSpec {
        format: SourceFormat::Xacml,
        name: "XACML",
        file_names: &[],
        suffixes: &[".xacml", ".xacml.xml", ".policy.xml"],
        extensions: &[],
        convert: crate::document::xacml::convert,
    },
];

/// Systems-biology models and their companions: SBML and CellML models,
/// SED-ML simulation descriptions, SBGN-ML maps, COMBINE (OMEX) archives,
/// NeuroML models and BioPAX pathways.
///
/// Their endings are tried in this order, after the exchange-record names
/// ([`EXCHANGE_RECORD_FORMATS`]) and before the SAT name. Before
/// they moved here, other checks stood between some of them (OCEL XML,
/// EnergyPlus, RINEX, SAT, XDMF, PVD, FDS and AbiWord); trying those after
/// the whole family picks the same format for every file name, because a
/// name can only end with two endings when one of the endings ends with
/// the other, and no ending here does that with an ending of those
/// formats. None of the family has an extension of its own: the extension
/// arms of [`SourceFormat::detect`] never named them.
const SYSTEMS_BIOLOGY_FORMATS: &[FormatSpec] = &[
    FormatSpec {
        format: SourceFormat::Sbml,
        name: "SBML",
        file_names: &[],
        suffixes: &[".sbml", ".sbml.xml"],
        extensions: &[],
        convert: crate::document::sbml::convert,
    },
    FormatSpec {
        format: SourceFormat::Cellml,
        name: "CELLML",
        file_names: &[],
        suffixes: &[".cellml", ".cellml.xml"],
        extensions: &[],
        convert: crate::document::cellml::convert,
    },
    FormatSpec {
        format: SourceFormat::Sedml,
        name: "SEDML",
        file_names: &[],
        suffixes: &[".sedml", ".sedml.xml", ".sed-ml.xml"],
        extensions: &[],
        convert: crate::document::sedml::convert,
    },
    FormatSpec {
        format: SourceFormat::Sbgnml,
        name: "SBGNML",
        file_names: &[],
        suffixes: &[".sbgn", ".sbgnml", ".sbgn.xml"],
        extensions: &[],
        convert: crate::document::sbgnml::convert,
    },
    FormatSpec {
        format: SourceFormat::Omex,
        name: "OMEX",
        file_names: &[],
        suffixes: &[".omex", ".omex.zip", ".combine"],
        extensions: &[],
        convert: crate::document::omex::convert,
    },
    FormatSpec {
        format: SourceFormat::Neuroml,
        name: "NEUROML",
        file_names: &[],
        suffixes: &[".nml", ".neuroml", ".neuroml.xml"],
        extensions: &[],
        convert: crate::document::neuroml::convert,
    },
    FormatSpec {
        format: SourceFormat::Biopax,
        name: "BIOPAX",
        file_names: &[],
        suffixes: &[".biopax", ".biopax.xml"],
        extensions: &[],
        convert: crate::document::biopax::convert,
    },
];

/// Print production, publishing and translation exchange files: XJDF job
/// tickets, IDML layouts, TMX translation memories, TBX termbases, ONIX
/// book metadata and AbiWord documents.
///
/// Their endings are tried in this order, first of all the file-name
/// checks. Before they moved here, other checks stood between some of them
/// (gbXML, FHIR XML, OAI-PMH, the checks from XPDL to FDS); trying those
/// after the whole family picks the same format for every file name,
/// because a name can only end with two endings when one of the endings
/// ends with the other, and no ending here does that with an ending of
/// those formats. `xjdf` was the only one with an extension arm in
/// [`SourceFormat::detect`].
const PUBLISHING_EXCHANGE_FORMATS: &[FormatSpec] = &[
    FormatSpec {
        format: SourceFormat::Xjdf,
        name: "XJDF",
        file_names: &[],
        suffixes: &[".xjdf"],
        extensions: &["xjdf"],
        convert: crate::document::jdf::convert_xjdf,
    },
    FormatSpec {
        format: SourceFormat::Idml,
        name: "IDML",
        file_names: &[],
        suffixes: &[".idml"],
        extensions: &[],
        convert: crate::document::idml::convert,
    },
    FormatSpec {
        format: SourceFormat::Tmx,
        name: "TMX",
        file_names: &[],
        suffixes: &[".tmx", ".tmx.xml"],
        extensions: &[],
        convert: crate::document::tmx::convert,
    },
    FormatSpec {
        format: SourceFormat::Tbx,
        name: "TBX",
        file_names: &[],
        suffixes: &[".tbx", ".tbx.xml"],
        extensions: &[],
        convert: crate::document::tbx::convert,
    },
    FormatSpec {
        format: SourceFormat::Onix,
        name: "ONIX",
        file_names: &[],
        suffixes: &[".onix", ".onix.xml", ".onix3"],
        extensions: &[],
        convert: crate::document::onix::convert,
    },
    FormatSpec {
        format: SourceFormat::Abiword,
        name: "ABIWORD",
        file_names: &[],
        suffixes: &[".abw"],
        extensions: &[],
        convert: crate::document::abiword::convert,
    },
];

/// Records exchanged between organisations in XML: FHIR resources, OAI-PMH
/// harvest responses, XPDL process definitions, CDA clinical documents,
/// ISO 20022 financial messages and OCEL event logs.
///
/// Their endings are tried in this order, after the building, survey and
/// simulation names ([`ENGINEERING_DATA_FORMATS`]) and before the
/// systems-biology names ([`SYSTEMS_BIOLOGY_FORMATS`]). Before they moved
/// here, the systems-biology names stood between ISO 20022 and OCEL
/// XML; trying them after the whole family picks the same format for every
/// file name, because a name can only end with two endings when one of the
/// endings ends with the other, and no ending here does that with an
/// ending of those formats. None of the family has an extension of its
/// own: the extension arms of [`SourceFormat::detect`] never named them.
const EXCHANGE_RECORD_FORMATS: &[FormatSpec] = &[
    FormatSpec {
        format: SourceFormat::FhirXml,
        name: "FHIR-XML",
        file_names: &[],
        suffixes: &[".fhir.xml", ".fhirxml"],
        extensions: &[],
        convert: crate::document::fhir_xml::convert,
    },
    FormatSpec {
        format: SourceFormat::OaiPmh,
        name: "OAIPMH",
        file_names: &[],
        suffixes: &[".oaipmh", ".oai-pmh", ".oai.xml"],
        extensions: &[],
        convert: crate::document::oaipmh::convert,
    },
    FormatSpec {
        format: SourceFormat::Xpdl,
        name: "XPDL",
        file_names: &[],
        suffixes: &[".xpdl", ".xpdl.xml"],
        extensions: &[],
        convert: crate::document::xpdl::convert,
    },
    FormatSpec {
        format: SourceFormat::Cda,
        name: "CDA",
        file_names: &[],
        suffixes: &[".cda", ".cda.xml", ".ccd.xml"],
        extensions: &[],
        convert: crate::document::cda::convert,
    },
    FormatSpec {
        format: SourceFormat::Iso20022,
        name: "ISO20022",
        file_names: &[],
        suffixes: &[".iso20022.xml", ".pain.xml", ".pacs.xml", ".camt.xml"],
        extensions: &[],
        convert: crate::document::iso20022::convert,
    },
    FormatSpec {
        format: SourceFormat::OcelXml,
        name: "OCEL-XML",
        file_names: &[],
        suffixes: &[".xmlocel", ".ocel.xml"],
        extensions: &[],
        convert: crate::document::ocel_xml::convert,
    },
];

/// Building, survey and simulation data: gbXML building models, EnergyPlus
/// input files and weather files, RINEX satellite observations, XDMF and
/// PVD indexes of simulation results, and FDS fire-simulation inputs.
///
/// Their endings are tried in this order, after the publishing names
/// ([`PUBLISHING_EXCHANGE_FORMATS`]) and before the exchange-record names
/// ([`EXCHANGE_RECORD_FORMATS`]). Before they moved here, the
/// exchange-record, systems-biology and SAT names stood between some of
/// them; trying those after the whole family picks the same format for
/// every file name, because a name can only end with two endings when one
/// of the endings ends with the other, and no ending here does that with
/// an ending of those formats. None of the family has an extension of its
/// own: the extension arms of [`SourceFormat::detect`] never named them.
const ENGINEERING_DATA_FORMATS: &[FormatSpec] = &[
    FormatSpec {
        format: SourceFormat::GbXml,
        name: "GBXML",
        file_names: &[],
        suffixes: &[".gbxml", ".gbxml.xml"],
        extensions: &[],
        convert: crate::document::gbxml::convert,
    },
    FormatSpec {
        format: SourceFormat::EnergyPlusIdf,
        name: "ENERGYPLUS-IDF",
        file_names: &[],
        suffixes: &[".idf", ".energyplus.idf"],
        extensions: &[],
        convert: crate::document::energyplus::convert_idf,
    },
    FormatSpec {
        format: SourceFormat::EnergyPlusEpw,
        name: "ENERGYPLUS-EPW",
        file_names: &[],
        suffixes: &[".epw", ".energyplus.epw"],
        extensions: &[],
        convert: crate::document::energyplus::convert_epw,
    },
    FormatSpec {
        format: SourceFormat::Rinex,
        name: "RINEX",
        file_names: &[],
        suffixes: &[".rnx", ".rinex", ".obs", ".nav", ".gnav"],
        extensions: &[],
        convert: crate::document::rinex::convert,
    },
    FormatSpec {
        format: SourceFormat::Xdmf,
        name: "XDMF",
        file_names: &[],
        suffixes: &[".xdmf", ".xmf"],
        extensions: &[],
        convert: crate::document::xdmf::convert,
    },
    FormatSpec {
        format: SourceFormat::Pvd,
        name: "PVD",
        file_names: &[],
        suffixes: &[".pvd"],
        extensions: &[],
        convert: crate::document::pvd::convert,
    },
    FormatSpec {
        format: SourceFormat::Fds,
        name: "FDS",
        file_names: &[],
        suffixes: &[".fds"],
        extensions: &[],
        convert: crate::document::fds::convert,
    },
];

/// Sequence, alignment and phylogeny files from bioinformatics: FASTA and
/// FASTQ sequences, WIG tracks, SAM alignments, MAF, Stockholm and Clustal
/// multiple alignments, Newick and NEXUS trees, and GenBank and EMBL
/// records.
///
/// None of them is named by a file-name ending: each is selected by its
/// extension alone, once no file-name check has matched, exactly as its
/// arm in the extension `match` of [`SourceFormat::detect`] selected it.
const BIOINFORMATICS_FORMATS: &[FormatSpec] = &[
    FormatSpec {
        format: SourceFormat::Fasta,
        name: "FASTA",
        file_names: &[],
        suffixes: &[],
        extensions: &["fa", "fasta", "fna", "faa"],
        convert: crate::document::fastx::convert_fasta,
    },
    FormatSpec {
        format: SourceFormat::Fastq,
        name: "FASTQ",
        file_names: &[],
        suffixes: &[],
        extensions: &["fq", "fastq"],
        convert: crate::document::fastx::convert_fastq,
    },
    FormatSpec {
        format: SourceFormat::Wig,
        name: "WIG",
        file_names: &[],
        suffixes: &[],
        extensions: &["wig", "wiggle"],
        convert: crate::document::wig::convert,
    },
    FormatSpec {
        format: SourceFormat::Sam,
        name: "SAM",
        file_names: &[],
        suffixes: &[],
        extensions: &["sam"],
        convert: crate::document::sam::convert,
    },
    FormatSpec {
        format: SourceFormat::Maf,
        name: "MAF",
        file_names: &[],
        suffixes: &[],
        extensions: &["maf"],
        convert: crate::document::maf::convert,
    },
    FormatSpec {
        format: SourceFormat::Newick,
        name: "NEWICK",
        file_names: &[],
        suffixes: &[],
        extensions: &["nwk", "newick", "tree"],
        convert: crate::document::newick::convert,
    },
    FormatSpec {
        format: SourceFormat::Stockholm,
        name: "STOCKHOLM",
        file_names: &[],
        suffixes: &[],
        extensions: &["sto", "stockholm"],
        convert: crate::document::stockholm::convert,
    },
    FormatSpec {
        format: SourceFormat::Clustal,
        name: "CLUSTAL",
        file_names: &[],
        suffixes: &[],
        extensions: &["aln", "clustal", "clustalw"],
        convert: crate::document::clustal::convert,
    },
    FormatSpec {
        format: SourceFormat::Nexus,
        name: "NEXUS",
        file_names: &[],
        suffixes: &[],
        extensions: &["nex", "nexus"],
        convert: crate::document::nexus::convert,
    },
    FormatSpec {
        format: SourceFormat::Genbank,
        name: "GENBANK",
        file_names: &[],
        suffixes: &[],
        extensions: &["gb", "gbk", "genbank"],
        convert: crate::document::genbank::convert,
    },
    FormatSpec {
        format: SourceFormat::Embl,
        name: "EMBL",
        file_names: &[],
        suffixes: &[],
        extensions: &["embl", "emb"],
        convert: crate::document::embl::convert,
    },
];

/// Outlook messages and calendar files: MSG messages, iCalendar files and
/// vCalendar 1.0 files.
///
/// None of them is named by a file-name ending: each is selected by its
/// extension alone, once no file-name check has matched, exactly as its
/// arm in the extension `match` of [`SourceFormat::detect`] selected it.
/// EML, EMLX, mbox and MHTML keep their arms there and in the converter
/// dispatch, because their converters exist only with the `mail` feature
/// and a build without it has to say so. vCard keeps its arms too, because
/// `.vcf` is read before it is chosen.
const MAIL_AND_CALENDAR_FORMATS: &[FormatSpec] = &[
    FormatSpec {
        format: SourceFormat::Msg,
        name: "MSG",
        file_names: &[],
        suffixes: &[],
        extensions: &["msg"],
        convert: crate::document::msg::convert,
    },
    FormatSpec {
        format: SourceFormat::Ical,
        name: "ICAL",
        file_names: &[],
        suffixes: &[],
        extensions: &["ics"],
        convert: crate::document::ical::convert,
    },
    FormatSpec {
        format: SourceFormat::Vcalendar,
        name: "VCALENDAR",
        file_names: &[],
        suffixes: &[],
        extensions: &["vcs"],
        convert: crate::document::ical::convert_vcalendar,
    },
];

/// Geospatial data: TopoJSON topologies, GPX tracks, WKT geometries, KML
/// documents and KMZ archives, shapefiles, dBASE attribute tables and ESRI
/// ASCII grids.
///
/// None of them is named by a file-name ending: each extension listed
/// selects its format alone, once no file-name check has matched, exactly
/// as its arm in the extension `match` of [`SourceFormat::detect`] selected
/// it. The grid lists no extension: `.asc` is also an LTspice schematic and
/// an AsciiDoc text, so a rule in [`EXTENSION_CONTENT_RULES`] reads the
/// file. GeoPackage keeps its arms in the `match` and in the converter
/// dispatch, because its converter exists only with the `sqlite` feature
/// and a build without it has to say so. GeoJSON, GML and the feeds have
/// rules of their own, because their files are read before a format is
/// chosen.
const GEOSPATIAL_FORMATS: &[FormatSpec] = &[
    FormatSpec {
        format: SourceFormat::TopoJson,
        name: "TOPOJSON",
        file_names: &[],
        suffixes: &[],
        extensions: &["topojson"],
        convert: crate::geospatial::topojson::convert,
    },
    FormatSpec {
        format: SourceFormat::Gpx,
        name: "GPX",
        file_names: &[],
        suffixes: &[],
        extensions: &["gpx"],
        convert: crate::geospatial::gpx::convert,
    },
    FormatSpec {
        format: SourceFormat::Wkt,
        name: "WKT",
        file_names: &[],
        suffixes: &[],
        extensions: &["wkt", "ewkt"],
        convert: crate::geospatial::wkt::convert,
    },
    FormatSpec {
        format: SourceFormat::Kml,
        name: "KML",
        file_names: &[],
        suffixes: &[],
        extensions: &["kml"],
        convert: crate::geospatial::kml::convert_kml,
    },
    FormatSpec {
        format: SourceFormat::Kmz,
        name: "KMZ",
        file_names: &[],
        suffixes: &[],
        extensions: &["kmz"],
        convert: crate::geospatial::kml::convert_kmz,
    },
    FormatSpec {
        format: SourceFormat::Shapefile,
        name: "SHAPEFILE",
        file_names: &[],
        suffixes: &[],
        extensions: &["shp"],
        convert: crate::geospatial::shapefile::convert,
    },
    FormatSpec {
        format: SourceFormat::Dbf,
        name: "DBF",
        file_names: &[],
        suffixes: &[],
        extensions: &["dbf"],
        convert: crate::geospatial::dbase::convert,
    },
    FormatSpec {
        format: SourceFormat::EsriAsciiGrid,
        name: "ESRI ASCII GRID",
        file_names: &[],
        suffixes: &[],
        extensions: &[],
        convert: crate::geospatial::ascii_grid::convert,
    },
];

/// Graphs and linked data: Turtle, N-Triples and N-Quads, RDF/XML, JSON-LD,
/// and the GraphML, GEXF and XGMML network files.
///
/// None of them is named by a file-name ending: each is selected by its
/// extension alone, once no file-name check has matched, exactly as its
/// arm in the extension `match` of [`SourceFormat::detect`] selected it.
const LINKED_DATA_FORMATS: &[FormatSpec] = &[
    FormatSpec {
        format: SourceFormat::RdfXml,
        name: "RDF-XML",
        file_names: &[],
        suffixes: &[],
        extensions: &["rdf"],
        convert: crate::document::rdfxml::convert,
    },
    FormatSpec {
        format: SourceFormat::Turtle,
        name: "TURTLE",
        file_names: &[],
        suffixes: &[],
        extensions: &["ttl", "nt", "nq"],
        convert: crate::document::turtle::convert,
    },
    FormatSpec {
        format: SourceFormat::JsonLd,
        name: "JSON-LD",
        file_names: &[],
        suffixes: &[],
        extensions: &["jsonld", "json-ld"],
        convert: crate::document::jsonld::convert,
    },
    FormatSpec {
        format: SourceFormat::Graphml,
        name: "GRAPHML",
        file_names: &[],
        suffixes: &[],
        extensions: &["graphml"],
        convert: crate::document::graphml::convert,
    },
    FormatSpec {
        format: SourceFormat::Gexf,
        name: "GEXF",
        file_names: &[],
        suffixes: &[],
        extensions: &["gexf"],
        convert: crate::document::gexf::convert,
    },
    FormatSpec {
        format: SourceFormat::Xgmml,
        name: "XGMML",
        file_names: &[],
        suffixes: &[],
        extensions: &["xgmml"],
        convert: crate::document::xgmml::convert,
    },
];

/// Process and model notations from the OMG: BPMN process diagrams, DMN
/// decision models, CMMN case models and XMI model interchange files.
///
/// None of them is named by a file-name ending: each is selected by its
/// extension alone, once no file-name check has matched, exactly as its
/// arm in the extension `match` of [`SourceFormat::detect`] selected it.
const PROCESS_MODEL_FORMATS: &[FormatSpec] = &[
    FormatSpec {
        format: SourceFormat::Bpmn,
        name: "BPMN",
        file_names: &[],
        suffixes: &[],
        extensions: &["bpmn", "bpmn2"],
        convert: crate::document::bpmn::convert,
    },
    FormatSpec {
        format: SourceFormat::Dmn,
        name: "DMN",
        file_names: &[],
        suffixes: &[],
        extensions: &["dmn"],
        convert: crate::document::dmn::convert,
    },
    FormatSpec {
        format: SourceFormat::Cmmn,
        name: "CMMN",
        file_names: &[],
        suffixes: &[],
        extensions: &["cmmn"],
        convert: crate::document::cmmn::convert,
    },
    FormatSpec {
        format: SourceFormat::Xmi,
        name: "XMI",
        file_names: &[],
        suffixes: &[],
        extensions: &["xmi"],
        convert: crate::document::xmi::convert,
    },
];

/// Chemical and crystal structure files: PDB entries, CIF and mmCIF data
/// blocks, CML documents, Tripos MOL2 molecules, and MDL reaction files,
/// molfiles and structure-data files.
///
/// None of them is named by a file-name ending: each is selected by its
/// extension alone, once no file-name check has matched, exactly as its
/// arm in the extension `match` of [`SourceFormat::detect`] selected it.
/// One reader takes both molfiles and structure-data files and is told
/// which of the two to read, so each of their converters passes its own
/// format.
const CHEMICAL_STRUCTURE_FORMATS: &[FormatSpec] = &[
    FormatSpec {
        format: SourceFormat::Pdb,
        name: "PDB",
        file_names: &[],
        suffixes: &[],
        extensions: &["pdb", "ent"],
        convert: crate::document::pdb::convert,
    },
    FormatSpec {
        format: SourceFormat::Cif,
        name: "CIF",
        file_names: &[],
        suffixes: &[],
        extensions: &["cif", "mmcif"],
        convert: crate::document::cif::convert,
    },
    FormatSpec {
        format: SourceFormat::Cml,
        name: "CML",
        file_names: &[],
        suffixes: &[],
        extensions: &["cml"],
        convert: crate::document::cml::convert,
    },
    FormatSpec {
        format: SourceFormat::Mol2,
        name: "MOL2",
        file_names: &[],
        suffixes: &[],
        extensions: &["mol2"],
        convert: crate::document::mol2::convert,
    },
    FormatSpec {
        format: SourceFormat::Rxn,
        name: "RXN",
        file_names: &[],
        suffixes: &[],
        extensions: &["rxn"],
        convert: crate::document::molfile::convert_rxn,
    },
    FormatSpec {
        format: SourceFormat::Mol,
        name: "MOL",
        file_names: &[],
        suffixes: &[],
        extensions: &["mol"],
        convert: |input, options, sink| {
            crate::document::molfile::convert(input, options, SourceFormat::Mol, sink)
        },
    },
    FormatSpec {
        format: SourceFormat::Sdf,
        name: "SDF",
        file_names: &[],
        suffixes: &[],
        extensions: &["sdf", "sd"],
        convert: |input, options, sink| {
            crate::document::molfile::convert(input, options, SourceFormat::Sdf, sink)
        },
    },
];

/// Authoring markup for articles and manuals: reStructuredText, Org mode,
/// Quarto and R Markdown, DITA topics and maps, and JATS articles.
///
/// None of them is named by a file-name ending: each is selected by its
/// extension alone, once no file-name check has matched, exactly as its
/// arm in the extension `match` of [`SourceFormat::detect`] selected it.
/// Markdown, AsciiDoc, HTML and DocBook keep their arms there.
const AUTHORING_MARKUP_FORMATS: &[FormatSpec] = &[
    FormatSpec {
        format: SourceFormat::Dita,
        name: "DITA",
        file_names: &[],
        suffixes: &[],
        extensions: &["dita", "ditamap"],
        convert: crate::document::dita::convert,
    },
    FormatSpec {
        format: SourceFormat::Jats,
        name: "JATS",
        file_names: &[],
        suffixes: &[],
        extensions: &["jats", "nxml"],
        convert: crate::document::jats::convert,
    },
    FormatSpec {
        format: SourceFormat::Quarto,
        name: "QUARTO",
        file_names: &[],
        suffixes: &[],
        extensions: &["qmd", "rmd", "rmarkdown"],
        convert: crate::document::quarto::convert,
    },
    FormatSpec {
        format: SourceFormat::Rst,
        name: "RST",
        file_names: &[],
        suffixes: &[],
        extensions: &["rst", "rest"],
        convert: crate::document::rst::convert,
    },
    FormatSpec {
        format: SourceFormat::Org,
        name: "ORG",
        file_names: &[],
        suffixes: &[],
        extensions: &["org"],
        convert: crate::document::orgmode::convert,
    },
];

/// Reference lists, translation catalogues and timed text: RIS and BibTeX
/// bibliographies, gettext PO catalogues, XLIFF translation files and TTML
/// captions.
///
/// None of them is named by a file-name ending: each is selected by its
/// extension alone, once no file-name check has matched, exactly as its
/// arm in the extension `match` of [`SourceFormat::detect`] selected it.
/// SRT, WebVTT and ASS subtitles keep their arms there and in the
/// converter dispatch, which passes their converter the subtitle kind.
const REFERENCE_AND_TRANSLATION_FORMATS: &[FormatSpec] = &[
    FormatSpec {
        format: SourceFormat::Ris,
        name: "RIS",
        file_names: &[],
        suffixes: &[],
        extensions: &["ris"],
        convert: crate::document::ris::convert,
    },
    FormatSpec {
        format: SourceFormat::Po,
        name: "PO",
        file_names: &[],
        suffixes: &[],
        extensions: &["po", "pot"],
        convert: crate::document::po::convert,
    },
    FormatSpec {
        format: SourceFormat::Bib,
        name: "BIB",
        file_names: &[],
        suffixes: &[],
        extensions: &["bib", "bibtex"],
        convert: crate::document::bib::convert,
    },
    FormatSpec {
        format: SourceFormat::Ttml,
        name: "TTML",
        file_names: &[],
        suffixes: &[],
        extensions: &["ttml", "dfxp"],
        convert: crate::document::ttml::convert,
    },
    FormatSpec {
        format: SourceFormat::Xliff,
        name: "XLIFF",
        file_names: &[],
        suffixes: &[],
        extensions: &["xlf", "xliff"],
        convert: crate::document::xliff::convert,
    },
];

/// Settings files and plain data tables: TOML documents, Java properties
/// files, DIF and SYLK spreadsheet interchange files and ARFF data sets.
///
/// None of them is named by a file-name ending: each is selected by its
/// extension alone, once no file-name check has matched, exactly as its
/// arm in the extension `match` of [`SourceFormat::detect`] selected it.
const SETTINGS_AND_TABLE_FORMATS: &[FormatSpec] = &[
    FormatSpec {
        format: SourceFormat::Toml,
        name: "TOML",
        file_names: &[],
        suffixes: &[],
        extensions: &["toml"],
        convert: crate::document::toml::convert,
    },
    FormatSpec {
        format: SourceFormat::Properties,
        name: "JAVA PROPERTIES",
        file_names: &[],
        suffixes: &[],
        extensions: &["properties"],
        convert: crate::document::properties::convert,
    },
    FormatSpec {
        format: SourceFormat::Dif,
        name: "DIF",
        file_names: &[],
        suffixes: &[],
        extensions: &["dif"],
        convert: crate::document::dif::convert,
    },
    FormatSpec {
        format: SourceFormat::Sylk,
        name: "SYLK",
        file_names: &[],
        suffixes: &[],
        extensions: &["slk"],
        convert: crate::document::sylk::convert,
    },
    FormatSpec {
        format: SourceFormat::Arff,
        name: "ARFF",
        file_names: &[],
        suffixes: &[],
        extensions: &["arff"],
        convert: crate::document::arff::convert,
    },
];

/// Threat intelligence exchanged as JSON: STIX bundles and TAXII
/// collections and envelopes.
///
/// Their endings are tried in this order, after the SPDX names and before
/// the ASAM OpenX endings, where their hand-written checks stood. They come
/// after the JUnit rule for `test-*.xml`, which no ending here can meet.
/// Neither has an extension of its own.
const THREAT_INTELLIGENCE_FORMATS: &[FormatSpec] = &[
    FormatSpec {
        format: SourceFormat::StixJson,
        name: "STIX-JSON",
        file_names: &[],
        suffixes: &[".stix.json", ".stix-json", ".stix"],
        extensions: &[],
        convert: crate::document::stix::convert,
    },
    FormatSpec {
        format: SourceFormat::TaxiiJson,
        name: "TAXII-JSON",
        file_names: &[],
        suffixes: &[".taxii.json", ".taxii-json", ".taxii"],
        extensions: &[],
        convert: crate::document::taxii::convert,
    },
];

/// XML documents of standards bodies: WSDL service descriptions, OPML
/// outlines, property lists, ISO 19115 geographic metadata, UBL business
/// documents, XBRL reports, LandXML survey data, MathML and S1000D data
/// modules.
///
/// Their endings are tried in this order, after the ASAM OpenX endings and
/// before the archival descriptions. That is after the JUnit rule for
/// `test-*.xml`, so `test-service.wsdl.xml` is still a JUnit report. Before
/// they moved here, other checks stood between some of them (the archival
/// descriptions, FDF and XFDF); trying those after the whole family picks
/// the same format for every file name, because a name can only end with
/// two endings when one of the endings ends with the other, and no ending
/// here does that with an ending of those formats. Every extension except
/// `gmd` is also an ending of the same format, so the endings decide it
/// first.
const STANDARD_DOCUMENT_FORMATS: &[FormatSpec] = &[
    FormatSpec {
        format: SourceFormat::Wsdl,
        name: "WSDL",
        file_names: &[],
        suffixes: &[".wsdl", ".wsdl.xml"],
        extensions: &["wsdl"],
        convert: crate::document::wsdl::convert,
    },
    FormatSpec {
        format: SourceFormat::Opml,
        name: "OPML",
        file_names: &[],
        suffixes: &[".opml", ".opml.xml"],
        extensions: &["opml"],
        convert: crate::document::opml::convert,
    },
    FormatSpec {
        format: SourceFormat::Plist,
        name: "PLIST",
        file_names: &[],
        suffixes: &[".plist", ".plist.xml"],
        extensions: &["plist"],
        convert: crate::document::plist::convert,
    },
    FormatSpec {
        format: SourceFormat::Iso19115,
        name: "ISO 19115",
        file_names: &[],
        suffixes: &[
            ".iso19115",
            ".iso19115.xml",
            ".iso19139",
            ".iso19139.xml",
            ".gmd.xml",
        ],
        extensions: &["iso19115", "iso19139", "gmd"],
        convert: crate::document::iso19115::convert,
    },
    FormatSpec {
        format: SourceFormat::Ubl,
        name: "UBL",
        file_names: &[],
        suffixes: &[".ubl", ".ubl.xml"],
        extensions: &["ubl"],
        convert: crate::document::ubl::convert,
    },
    FormatSpec {
        format: SourceFormat::Xbrl,
        name: "XBRL",
        file_names: &[],
        suffixes: &[".xbrl", ".xbrl.xml", ".xbrli"],
        extensions: &["xbrl", "xbrli"],
        convert: crate::document::xbrl::convert,
    },
    FormatSpec {
        format: SourceFormat::LandXml,
        name: "LANDXML",
        file_names: &[],
        suffixes: &[".landxml", ".landxml.xml"],
        extensions: &["landxml"],
        convert: crate::document::landxml::convert,
    },
    FormatSpec {
        format: SourceFormat::Mathml,
        name: "MATHML",
        file_names: &[],
        suffixes: &[".mathml", ".mathml.xml", ".mml"],
        extensions: &["mathml", "mml"],
        convert: crate::document::mathml::convert,
    },
    FormatSpec {
        format: SourceFormat::S1000d,
        name: "S1000D",
        file_names: &[],
        suffixes: &[".s1000d", ".dmodule", ".dmodule.xml"],
        extensions: &["s1000d", "dmodule"],
        convert: crate::document::s1000d::convert,
    },
];

/// 3D city models: CityGML and CityJSON.
///
/// Their endings are tried in this order, after the library records and
/// before the compound endings ([`COMPOUND_ENDING_FORMATS`]), where their
/// hand-written checks stood.
/// Neither has an extension of its own; a `.gml` file is CityGML only when
/// its content says so.
const CITY_MODEL_FORMATS: &[FormatSpec] = &[
    FormatSpec {
        format: SourceFormat::CityGml,
        name: "CITYGML",
        file_names: &[],
        suffixes: &[".citygml", ".citygml.xml", ".citygml.gml"],
        extensions: &[],
        convert: crate::document::citygml::convert,
    },
    FormatSpec {
        format: SourceFormat::CityJson,
        name: "CITYJSON",
        file_names: &[],
        suffixes: &[".cityjson", ".city.json", ".cityjson.json"],
        extensions: &[],
        convert: crate::document::cityjson::convert,
    },
];

/// Formats named by a compound ending whose last part alone would say
/// something else, such as `.chart.json`, `.nii.gz`, `.drawio.xml` or
/// `.k8s.yaml`: charts and diagrams, compressed science images, API and
/// schema descriptions, web archives and deployment files.
///
/// Their names are tried in this order, after the city models and before
/// the DICOM names, where their hand-written chain stood. They come after
/// the JUnit rule for `test-*.xml`, so `test-page.drawio.xml` is still a
/// JUnit report. Compose is also selected by four whole file names. The
/// extensions are looked up only once no file-name check and no other
/// extension arm of [`SourceFormat::detect`] has decided; `.json`, `.yaml`
/// and `.yml` files without one of these endings are sniffed by their
/// content instead.
const COMPOUND_ENDING_FORMATS: &[FormatSpec] = &[
    FormatSpec {
        format: SourceFormat::Chart,
        name: "CHART",
        file_names: &[],
        suffixes: &[".chart.json"],
        extensions: &["chart"],
        convert: crate::chart::convert,
    },
    FormatSpec {
        format: SourceFormat::Fb2,
        name: "FB2",
        file_names: &[],
        suffixes: &[".fb2.zip"],
        extensions: &["fb2"],
        convert: crate::document::fb2::convert,
    },
    FormatSpec {
        format: SourceFormat::Nifti,
        name: "NIFTI",
        file_names: &[],
        suffixes: &[".nii.gz"],
        extensions: &["nii"],
        convert: crate::document::nifti::convert,
    },
    FormatSpec {
        format: SourceFormat::Fits,
        name: "FITS",
        file_names: &[],
        suffixes: &[".fits.gz"],
        extensions: &["fits", "fit", "fts"],
        convert: crate::document::fits::convert,
    },
    FormatSpec {
        format: SourceFormat::Mrc,
        name: "MRC",
        file_names: &[],
        suffixes: &[".mrc.gz"],
        extensions: &["mrc", "map"],
        convert: crate::document::mrc::convert,
    },
    FormatSpec {
        format: SourceFormat::Excalidraw,
        name: "EXCALIDRAW",
        file_names: &[],
        suffixes: &[".excalidraw.json"],
        extensions: &["excalidraw"],
        convert: crate::diagram::excalidraw::convert,
    },
    FormatSpec {
        format: SourceFormat::Drawio,
        name: "DRAWIO",
        file_names: &[],
        suffixes: &[".drawio.xml", ".dio.xml"],
        extensions: &["drawio", "dio"],
        convert: crate::drawio::convert,
    },
    FormatSpec {
        format: SourceFormat::Openapi,
        name: "OPENAPI",
        file_names: &[],
        suffixes: &[
            ".openapi.json",
            ".swagger.json",
            ".openapi.yaml",
            ".openapi.yml",
            ".swagger.yaml",
            ".swagger.yml",
        ],
        extensions: &[],
        convert: crate::document::openapi::convert,
    },
    FormatSpec {
        format: SourceFormat::Asyncapi,
        name: "ASYNCAPI",
        file_names: &[],
        suffixes: &[".asyncapi.json", ".asyncapi.yaml", ".asyncapi.yml"],
        extensions: &[],
        convert: crate::document::asyncapi::convert,
    },
    FormatSpec {
        format: SourceFormat::Warc,
        name: "WARC",
        file_names: &[],
        suffixes: &[".warc", ".warc.gz"],
        extensions: &["warc"],
        convert: crate::document::warc::convert,
    },
    FormatSpec {
        format: SourceFormat::Postman,
        name: "POSTMAN",
        file_names: &[],
        suffixes: &[".postman_collection.json"],
        extensions: &["postman_collection"],
        convert: crate::document::postman::convert,
    },
    FormatSpec {
        format: SourceFormat::Graphql,
        name: "GRAPHQL",
        file_names: &[],
        suffixes: &[".graphql", ".graphqls"],
        extensions: &["graphql", "graphqls", "gql"],
        convert: crate::document::graphql::convert,
    },
    FormatSpec {
        format: SourceFormat::Protobuf,
        name: "PROTOBUF",
        file_names: &[],
        suffixes: &[".proto"],
        extensions: &["proto"],
        convert: crate::document::protobuf::convert,
    },
    FormatSpec {
        format: SourceFormat::Kubernetes,
        name: "KUBERNETES",
        file_names: &[],
        suffixes: &[
            ".k8s.yaml",
            ".k8s.yml",
            ".kubernetes.yaml",
            ".kubernetes.yml",
            ".kube.yaml",
            ".kube.yml",
        ],
        extensions: &[],
        convert: crate::document::kubernetes::convert,
    },
    FormatSpec {
        format: SourceFormat::Compose,
        name: "COMPOSE",
        file_names: &[
            "compose.yaml",
            "compose.yml",
            "docker-compose.yaml",
            "docker-compose.yml",
        ],
        suffixes: &[".compose.yaml", ".compose.yml"],
        extensions: &[],
        convert: crate::document::compose::convert,
    },
    FormatSpec {
        format: SourceFormat::JsonSchema,
        name: "JSONSCHEMA",
        file_names: &[],
        suffixes: &[
            ".schema.json",
            ".jsonschema",
            ".schema.yaml",
            ".schema.yml",
            ".jsonschema.yaml",
            ".jsonschema.yml",
        ],
        extensions: &[],
        convert: crate::document::jsonschema::convert,
    },
];

/// Reports that test runs leave behind: JUnit results, coverage reports
/// (JaCoCo, Cobertura) and LCOV traces. CI tools write them under fixed
/// names such as `junit.xml` or `lcov.info`, so whole file names select
/// them as well as endings.
///
/// Their names are tried in this order, after the GitHub workflow check and
/// before the OpenFOAM field names, where their hand-written checks stood.
/// One more rule names a JUnit report and stays hand-written in
/// [`SourceFormat::detect`], just before this family: a name that starts
/// with `test-` and ends with `.xml`. None has an extension of its own: an
/// `.xml` file is matched by its root element and an `.info` or `.lcov`
/// file by its content.
const TEST_REPORT_FORMATS: &[FormatSpec] = &[
    FormatSpec {
        format: SourceFormat::Junit,
        name: "JUNIT",
        file_names: &["junit.xml", "test-results.xml", "test-report.xml"],
        suffixes: &[".junit.xml", ".junit-report.xml", ".test-results.xml"],
        extensions: &[],
        convert: crate::document::junit::convert,
    },
    FormatSpec {
        format: SourceFormat::Coverage,
        name: "COVERAGE",
        file_names: &["jacoco.xml", "cobertura.xml", "coverage.xml"],
        suffixes: &[".jacoco.xml", ".cobertura.xml", ".coverage.xml"],
        extensions: &[],
        convert: crate::document::coverage::convert,
    },
    FormatSpec {
        format: SourceFormat::Lcov,
        name: "LCOV",
        file_names: &["lcov.info", "coverage.info"],
        suffixes: &[".lcov.info"],
        extensions: &[],
        convert: crate::document::lcov::convert,
    },
];

/// Reports that build and delivery pipelines produce as JSON, XML or
/// tagged text: SARIF analysis results, Terraform plans, and CycloneDX and
/// SPDX bills of materials.
///
/// Their names are tried in this order, after the JSON records
/// ([`JSON_RECORD_FORMATS`]) and before the threat intelligence endings,
/// where their hand-written checks stood. None has an extension of its
/// own; a `.json` or `.xml` file without one of these names is sniffed by
/// its content instead.
const BUILD_REPORT_FORMATS: &[FormatSpec] = &[
    FormatSpec {
        format: SourceFormat::Sarif,
        name: "SARIF",
        file_names: &[],
        suffixes: &[".sarif", ".sarif.json"],
        extensions: &[],
        convert: crate::document::sarif::convert,
    },
    FormatSpec {
        format: SourceFormat::TerraformPlan,
        name: "TERRAFORM-PLAN",
        file_names: &["tfplan.json", "terraform-plan.json"],
        suffixes: &[".tfplan.json", ".terraform-plan.json"],
        extensions: &[],
        convert: crate::document::terraform::convert,
    },
    FormatSpec {
        format: SourceFormat::CycloneDx,
        name: "CYCLONEDX",
        file_names: &["bom.json", "bom.xml"],
        suffixes: &[".cdx.json", ".cdx.xml"],
        extensions: &[],
        convert: crate::document::cyclonedx::convert,
    },
    FormatSpec {
        format: SourceFormat::Spdx,
        name: "SPDX",
        file_names: &["spdx.json", "sbom.spdx.json", "spdx"],
        suffixes: &[".spdx.json", ".spdx", ".spdx.txt"],
        extensions: &[],
        convert: crate::document::spdx::convert,
    },
];

/// Genome annotations and tracks: GFF3, GTF, BED and bedGraph.
///
/// One converter reads GFF3 and GTF and another BED and bedGraph, each
/// told which of its two formats the file is; the descriptors pass that
/// argument. They have no file-name endings: the extensions are looked up
/// once no file-name check and no other extension arm of
/// [`SourceFormat::detect`] has decided, and a file without one of them is
/// sniffed by its content.
const GENOME_ANNOTATION_FORMATS: &[FormatSpec] = &[
    FormatSpec {
        format: SourceFormat::Gff3,
        name: "GFF3",
        file_names: &[],
        suffixes: &[],
        extensions: &["gff", "gff3"],
        convert: |input, options, sink| {
            crate::document::gff::convert(
                input,
                options,
                sink,
                crate::document::gff::FeatureFormat::Gff3,
            )
        },
    },
    FormatSpec {
        format: SourceFormat::Gtf,
        name: "GTF",
        file_names: &[],
        suffixes: &[],
        extensions: &["gtf"],
        convert: |input, options, sink| {
            crate::document::gff::convert(
                input,
                options,
                sink,
                crate::document::gff::FeatureFormat::Gtf,
            )
        },
    },
    FormatSpec {
        format: SourceFormat::Bed,
        name: "BED",
        file_names: &[],
        suffixes: &[],
        extensions: &["bed", "bed3", "bed4", "bed5", "bed6", "bed9", "bed12"],
        convert: |input, options, sink| {
            crate::document::bed::convert(
                input,
                options,
                sink,
                crate::document::bed::BedFormat::Bed,
            )
        },
    },
    FormatSpec {
        format: SourceFormat::BedGraph,
        name: "BEDGRAPH",
        file_names: &[],
        suffixes: &[],
        extensions: &["bedgraph", "bg"],
        convert: |input, options, sink| {
            crate::document::bed::convert(
                input,
                options,
                sink,
                crate::document::bed::BedFormat::BedGraph,
            )
        },
    },
];

/// Subtitle files: SubRip, WebVTT and Advanced SubStation Alpha (also the
/// older `.ssa`).
///
/// One converter reads all three, told which one the file is; the
/// descriptors pass that argument. They have no file-name endings: the
/// extensions are looked up once no file-name check and no other extension
/// arm of [`SourceFormat::detect`] has decided.
const SUBTITLE_FORMATS: &[FormatSpec] = &[
    FormatSpec {
        format: SourceFormat::Srt,
        name: "SRT",
        file_names: &[],
        suffixes: &[],
        extensions: &["srt"],
        convert: |input, options, sink| {
            crate::document::subtitle::convert(
                input,
                options,
                sink,
                crate::document::subtitle::SubtitleKind::Srt,
            )
        },
    },
    FormatSpec {
        format: SourceFormat::Vtt,
        name: "VTT",
        file_names: &[],
        suffixes: &[],
        extensions: &["vtt"],
        convert: |input, options, sink| {
            crate::document::subtitle::convert(
                input,
                options,
                sink,
                crate::document::subtitle::SubtitleKind::Vtt,
            )
        },
    },
    FormatSpec {
        format: SourceFormat::Ass,
        name: "ASS",
        file_names: &[],
        suffixes: &[],
        extensions: &["ass", "ssa"],
        convert: |input, options, sink| {
            crate::document::subtitle::convert(
                input,
                options,
                sink,
                crate::document::subtitle::SubtitleKind::Ass,
            )
        },
    },
];

/// Office documents: PowerPoint, Excel, Access and Word files, both the
/// Open XML packages and the older binary files, RTF, Hangul HWPX and Apple
/// iWork documents.
///
/// None of them is named by a file-name ending: each is selected by its
/// extension alone, once no file-name check has matched, exactly as its
/// arm in the extension `match` of [`SourceFormat::detect`] selected it.
/// The content of the file decides two more extensions: `.dot`, a Word
/// template or a Graphviz graph, stays in that `match`, and `.key`, a
/// Keynote package or an LS-DYNA deck, has a rule in
/// [`EXTENSION_CONTENT_RULES`].
const OFFICE_DOCUMENT_FORMATS: &[FormatSpec] = &[
    FormatSpec {
        format: SourceFormat::Pptx,
        name: "PPTX",
        file_names: &[],
        suffixes: &[],
        extensions: &[
            "pptx", "pptm", "potx", "potm", "ppsx", "ppam", "sldx", "sldm",
        ],
        convert: crate::ooxml::pptx::convert,
    },
    FormatSpec {
        format: SourceFormat::Ppt,
        name: "PPT",
        file_names: &[],
        suffixes: &[],
        extensions: &["ppt"],
        convert: crate::document::legacy_ppt::convert,
    },
    FormatSpec {
        format: SourceFormat::Xlsx,
        name: "XLSX",
        file_names: &[],
        suffixes: &[],
        extensions: &["xlsx", "xlsm", "xltx", "xltm", "xlam"],
        convert: crate::ooxml::xlsx::convert,
    },
    FormatSpec {
        format: SourceFormat::Xlsb,
        name: "XLSB",
        file_names: &[],
        suffixes: &[],
        extensions: &["xlsb"],
        convert: crate::ooxml::xlsb::convert,
    },
    FormatSpec {
        format: SourceFormat::Xls,
        name: "XLS",
        file_names: &[],
        suffixes: &[],
        extensions: &["xls", "xlt", "xla"],
        convert: crate::ooxml::xls::convert,
    },
    FormatSpec {
        format: SourceFormat::Access,
        name: "ACCESS",
        file_names: &[],
        suffixes: &[],
        extensions: &[
            "accdb", "accde", "accdr", "mdb", "mde", "mda", "mdt", "accdt", "ade",
        ],
        convert: crate::document::access::convert,
    },
    FormatSpec {
        format: SourceFormat::Docx,
        name: "DOCX",
        file_names: &[],
        suffixes: &[],
        extensions: &["docx", "docm", "dotx", "dotm"],
        convert: crate::ooxml::docx::convert,
    },
    FormatSpec {
        format: SourceFormat::Doc,
        name: "DOC",
        file_names: &[],
        suffixes: &[],
        extensions: &["doc"],
        convert: |input, options, sink| {
            crate::document::legacy_doc::convert(input, options, "doc", sink)
        },
    },
    FormatSpec {
        format: SourceFormat::Rtf,
        name: "RTF",
        file_names: &[],
        suffixes: &[],
        extensions: &["rtf"],
        convert: crate::document::rtf::convert,
    },
    FormatSpec {
        format: SourceFormat::Hwpx,
        name: "HWPX",
        file_names: &[],
        suffixes: &[],
        extensions: &["hwpx"],
        convert: crate::document::hwpx::convert,
    },
    FormatSpec {
        format: SourceFormat::Iwork,
        name: "IWORK",
        file_names: &[],
        suffixes: &[],
        extensions: &["pages", "numbers"],
        convert: crate::document::iwork::convert,
    },
];

/// OpenDocument files: text, spreadsheet, presentation, drawing and formula
/// documents, as packages, as flat XML and as the StarOffice files that
/// came before them.
///
/// None of them is named by a file-name ending: each is selected by its
/// extension alone, once no file-name check has matched, exactly as its
/// arm in the extension `match` of [`SourceFormat::detect`] selected it.
/// Two extensions stay in that `match` because the content of the file
/// decides them: `.stc` is a StarOffice Calc template or a Gerber layer, and
/// `.odf` is a formula only when its package says so.
const OPEN_DOCUMENT_FORMATS: &[FormatSpec] = &[
    FormatSpec {
        format: SourceFormat::Odt,
        name: "ODT",
        file_names: &[],
        suffixes: &[],
        extensions: &["odt", "ott", "fodt", "sxw", "stw", "sxg"],
        convert: crate::document::odt::convert,
    },
    FormatSpec {
        format: SourceFormat::Ods,
        name: "ODS",
        file_names: &[],
        suffixes: &[],
        extensions: &["ods", "ots", "fods", "sxc"],
        convert: crate::document::ods::convert,
    },
    FormatSpec {
        format: SourceFormat::Odp,
        name: "ODP",
        file_names: &[],
        suffixes: &[],
        extensions: &["odp", "otp", "fodp", "sxi", "sti"],
        convert: crate::document::odp::convert,
    },
    FormatSpec {
        format: SourceFormat::Odg,
        name: "ODG",
        file_names: &[],
        suffixes: &[],
        extensions: &["odg", "otg", "fodg", "sxd", "std"],
        convert: crate::document::odg::convert,
    },
    FormatSpec {
        format: SourceFormat::OdfFormula,
        name: "ODF",
        file_names: &[],
        suffixes: &[],
        extensions: &["fodf"],
        convert: crate::document::odf_formula::convert,
    },
];

/// E-books and written documents kept as marked-up text: EPUB, Mobipocket
/// and comic book archives, HTML, Markdown, AsciiDoc, DocBook, LaTeX and
/// plain text.
///
/// None of them is named by a file-name ending: each is selected by its
/// extension alone, once no file-name check has matched, exactly as its
/// arm in the extension `match` of [`SourceFormat::detect`] selected it.
/// Plain text lists no extension here: `document::plaintext` decides its
/// extensions and file names before any extension is looked at, so `.txt`
/// is plain text, not Markdown, and a memo keeps its line breaks and its
/// `#` and `*` as written. `.asc` is listed by no descriptor: a rule in
/// [`EXTENSION_CONTENT_RULES`] reads the file, which is AsciiDoc unless it
/// is a grid or a schematic.
const BOOK_AND_MARKUP_FORMATS: &[FormatSpec] = &[
    FormatSpec {
        format: SourceFormat::Epub,
        name: "EPUB",
        file_names: &[],
        suffixes: &[],
        extensions: &["epub"],
        convert: crate::document::epub::convert,
    },
    FormatSpec {
        format: SourceFormat::Mobi,
        name: "MOBI",
        file_names: &[],
        suffixes: &[],
        extensions: &["mobi", "prc", "azw"],
        convert: crate::document::mobi::convert,
    },
    FormatSpec {
        format: SourceFormat::Cbz,
        name: "CBZ",
        file_names: &[],
        suffixes: &[],
        extensions: &["cbz"],
        convert: crate::document::cbz::convert,
    },
    FormatSpec {
        format: SourceFormat::Html,
        name: "HTML",
        file_names: &[],
        suffixes: &[],
        extensions: &["html", "htm", "xhtml"],
        convert: crate::document::html::convert,
    },
    FormatSpec {
        format: SourceFormat::Markdown,
        name: "MARKDOWN",
        file_names: &[],
        suffixes: &[],
        extensions: &["md", "markdown", "mdown", "mkd", "mkdn", "mdwn", "mdx"],
        convert: crate::document::markdown::convert,
    },
    FormatSpec {
        format: SourceFormat::Asciidoc,
        name: "ASCIIDOC",
        file_names: &[],
        suffixes: &[],
        extensions: &["adoc", "asciidoc"],
        convert: crate::document::asciidoc::convert,
    },
    FormatSpec {
        format: SourceFormat::Docbook,
        name: "DOCBOOK",
        file_names: &[],
        suffixes: &[],
        extensions: &["dbk", "docbook"],
        convert: crate::document::docbook::convert,
    },
    FormatSpec {
        format: SourceFormat::Tex,
        name: "TEX",
        file_names: &[],
        suffixes: &[],
        extensions: &["tex", "latex", "ltx"],
        convert: crate::math::convert,
    },
    FormatSpec {
        format: SourceFormat::Text,
        name: "TEXT",
        file_names: &[],
        suffixes: &[],
        extensions: &[],
        convert: crate::document::plaintext::convert,
    },
];

/// PDF, the files that travel with it and the other page descriptions: PDF
/// itself, FDF and XFDF form data, XMP metadata, XFA form packages (XDP),
/// PostScript and XPS.
///
/// Only the form data files are named by a file-name ending. Their endings
/// are tried in this order, after the archival description endings and
/// before the library record endings, where their hand-written checks
/// stood. The other formats are selected by their extension alone, once no
/// file-name check has matched, exactly as their arms in the extension
/// `match` of [`SourceFormat::detect`] selected them.
const PDF_AND_PRINT_FORMATS: &[FormatSpec] = &[
    FormatSpec {
        format: SourceFormat::Fdf,
        name: "FDF",
        file_names: &[],
        suffixes: &[".fdf"],
        extensions: &["fdf"],
        convert: crate::document::fdf::convert,
    },
    FormatSpec {
        format: SourceFormat::Xfdf,
        name: "XFDF",
        file_names: &[],
        suffixes: &[".xfdf", ".xfdf.xml"],
        extensions: &["xfdf"],
        convert: crate::document::xfdf::convert,
    },
    FormatSpec {
        format: SourceFormat::Pdf,
        name: "PDF",
        file_names: &[],
        suffixes: &[],
        extensions: &["pdf"],
        convert: crate::pdf::convert,
    },
    FormatSpec {
        format: SourceFormat::Xmp,
        name: "XMP",
        file_names: &[],
        suffixes: &[],
        extensions: &["xmp"],
        convert: crate::document::xmp::convert,
    },
    FormatSpec {
        format: SourceFormat::Xdp,
        name: "XDP",
        file_names: &[],
        suffixes: &[],
        extensions: &["xdp"],
        convert: crate::document::xdp::convert,
    },
    FormatSpec {
        format: SourceFormat::Eps,
        name: "EPS",
        file_names: &[],
        suffixes: &[],
        extensions: &["eps", "ps"],
        convert: crate::document::eps::convert,
    },
    FormatSpec {
        format: SourceFormat::Xps,
        name: "XPS",
        file_names: &[],
        suffixes: &[],
        extensions: &["xps", "oxps", "dwfx"],
        convert: crate::document::xps::convert,
    },
];

/// Diagrams: Graphviz, Mermaid, PlantUML and D2 sources, XMind mind maps
/// and Visio drawings in their package and XML forms.
///
/// None of them is named by a file-name ending: each is selected by its
/// extension alone, once no file-name check has matched, exactly as its
/// arm in the extension `match` of [`SourceFormat::detect`] selected it.
/// `.dot` stays in that `match`, because its content chooses between a
/// Graphviz graph and a Word template. The older binary Visio files stay
/// there too: their reader is left out of WebAssembly builds, and these
/// tables are compiled for every target.
///
/// A Visio drawing is read as the older XML when it is named `.vdx` and as
/// a package otherwise, as before.
const DIAGRAM_FORMATS: &[FormatSpec] = &[
    FormatSpec {
        format: SourceFormat::Dot,
        name: "DOT",
        file_names: &[],
        suffixes: &[],
        extensions: &["gv"],
        convert: crate::diagram::convert,
    },
    FormatSpec {
        format: SourceFormat::Mermaid,
        name: "MERMAID",
        file_names: &[],
        suffixes: &[],
        extensions: &["mmd", "mermaid"],
        convert: crate::diagram::convert,
    },
    FormatSpec {
        format: SourceFormat::PlantUml,
        name: "PLANTUML",
        file_names: &[],
        suffixes: &[],
        extensions: &["puml", "plantuml", "iuml", "pu", "wsd"],
        convert: crate::diagram::plantuml::convert,
    },
    FormatSpec {
        format: SourceFormat::D2,
        name: "D2",
        file_names: &[],
        suffixes: &[],
        extensions: &["d2"],
        convert: crate::diagram::d2::convert,
    },
    FormatSpec {
        format: SourceFormat::Xmind,
        name: "XMIND",
        file_names: &[],
        suffixes: &[],
        extensions: &["xmind"],
        convert: crate::document::xmind::convert,
    },
    FormatSpec {
        format: SourceFormat::Visio,
        name: "VISIO",
        file_names: &[],
        suffixes: &[],
        extensions: &["vsdx", "vsdm", "vstx", "vstm", "vdx"],
        convert: |input, options, sink| {
            if input
                .extension()
                .and_then(|extension| extension.to_str())
                .is_some_and(|extension| extension.eq_ignore_ascii_case("vdx"))
            {
                crate::document::vdx::convert(input, options, sink)
            } else {
                crate::document::vsdx::convert(input, options, sink)
            }
        },
    },
];

/// Pictures: raster images that are traced into paths, TIFF, SVG and its
/// gzip-compressed form, Windows metafiles, and the text files a QR code is
/// drawn from.
///
/// None of them is named by a file-name ending: each is selected by its
/// extension alone, once no file-name check has matched, exactly as its
/// arm in the extension `match` of [`SourceFormat::detect`] selected it.
/// JPEG 2000 is not here: its reader is left out of WebAssembly builds, and
/// these tables are compiled for every target.
const IMAGE_FORMATS: &[FormatSpec] = &[
    FormatSpec {
        format: SourceFormat::Raster,
        name: "RASTER",
        file_names: &[],
        suffixes: &[],
        extensions: &[
            "png", "jpg", "jpeg", "jpe", "jfif", "bmp", "dib", "gif", "webp", "pbm", "pgm", "ppm",
            "pnm", "pam",
        ],
        convert: crate::vectorize::convert,
    },
    FormatSpec {
        format: SourceFormat::Tiff,
        name: "TIFF",
        file_names: &[],
        suffixes: &[],
        extensions: &["tif", "tiff"],
        convert: crate::document::tiff::convert,
    },
    FormatSpec {
        format: SourceFormat::Svg,
        name: "SVG",
        file_names: &[],
        suffixes: &[],
        extensions: &["svg", "svgz"],
        convert: crate::svg::convert,
    },
    FormatSpec {
        format: SourceFormat::Emf,
        name: "EMF",
        file_names: &[],
        suffixes: &[],
        extensions: &["emf", "wmf"],
        convert: crate::metafile::convert,
    },
    FormatSpec {
        format: SourceFormat::Qr,
        name: "QR",
        file_names: &[],
        suffixes: &[],
        extensions: &["qr", "qrcode"],
        convert: crate::qr::convert,
    },
];

/// General data files and the records read as tables or trees: CSV, JSON,
/// JSON text sequences, YAML and XML, SpreadsheetML 2003, Microsoft Project
/// XML, ReqIF, UniProt entries, HTTP archives, web archive collections
/// (WACZ), Jupyter notebooks and GitHub Actions workflows.
///
/// None of them is named by a file-name ending here: each extension listed
/// selects its format alone, once no file-name check has matched, exactly
/// as its arm in the extension `match` of [`SourceFormat::detect`] selected
/// it. JSON, YAML and XML list no extension: `.json`, `.yaml`, `.yml` and
/// `.xml` stay in that `match`, where the content of the file chooses among
/// the many vocabularies written in them and these three are what is left.
/// Two more checks stay there too: `.reqif.xml`, which is looked at for a
/// `.xml` file only, and a workflow, which is known by its
/// `.github/workflows` directory or by its content. `.dat` is a UniProt
/// entry only when it reads as one, by a rule in
/// [`EXTENSION_CONTENT_RULES`].
const DATA_DOCUMENT_FORMATS: &[FormatSpec] = &[
    FormatSpec {
        format: SourceFormat::Csv,
        name: "CSV",
        file_names: &[],
        suffixes: &[],
        extensions: &["csv", "tsv", "tab"],
        convert: crate::table::convert,
    },
    FormatSpec {
        format: SourceFormat::Json,
        name: "JSON",
        file_names: &[],
        suffixes: &[],
        extensions: &[],
        convert: crate::document::json::convert,
    },
    FormatSpec {
        format: SourceFormat::JsonSeq,
        name: "JSONSEQ",
        file_names: &[],
        suffixes: &[],
        extensions: &["jsons", "jsonseq", "jsonl"],
        convert: crate::document::json_seq::convert,
    },
    FormatSpec {
        format: SourceFormat::Yaml,
        name: "YAML",
        file_names: &[],
        suffixes: &[],
        extensions: &[],
        convert: crate::document::yaml::convert,
    },
    FormatSpec {
        format: SourceFormat::Xml,
        name: "XML",
        file_names: &[],
        suffixes: &[],
        extensions: &[],
        convert: crate::document::xml::convert,
    },
    FormatSpec {
        format: SourceFormat::Spreadsheetml,
        name: "SPREADSHEETML",
        file_names: &[],
        suffixes: &[],
        extensions: &["spreadsheetml", "xmlss"],
        convert: crate::document::spreadsheetml::convert,
    },
    FormatSpec {
        format: SourceFormat::ProjectXml,
        name: "MS PROJECT XML",
        file_names: &[],
        suffixes: &[],
        extensions: &["mspdi"],
        convert: crate::document::msproject::convert,
    },
    FormatSpec {
        format: SourceFormat::Reqif,
        name: "REQIF",
        file_names: &[],
        suffixes: &[],
        extensions: &["reqif"],
        convert: crate::document::reqif::convert,
    },
    FormatSpec {
        format: SourceFormat::Uniprot,
        name: "UNIPROT",
        file_names: &[],
        suffixes: &[],
        extensions: &["uniprot", "swissprot"],
        convert: crate::document::uniprot::convert,
    },
    FormatSpec {
        format: SourceFormat::Har,
        name: "HAR",
        file_names: &[],
        suffixes: &[],
        extensions: &["har"],
        convert: crate::document::har::convert,
    },
    FormatSpec {
        format: SourceFormat::Wacz,
        name: "WACZ",
        file_names: &[],
        suffixes: &[],
        extensions: &["wacz"],
        convert: crate::document::wacz::convert,
    },
    FormatSpec {
        format: SourceFormat::Jupyter,
        name: "JUPYTER",
        file_names: &[],
        suffixes: &[],
        extensions: &["ipynb"],
        convert: |input, options, sink| {
            let file = std::fs::File::open(input)?;
            crate::document::jupyter::convert(file, options, sink)
        },
    },
    FormatSpec {
        format: SourceFormat::GithubActions,
        name: "GITHUB-ACTIONS",
        file_names: &[],
        suffixes: &[],
        extensions: &[],
        convert: crate::document::github_actions::convert,
    },
];

/// Product and plant data exchanged between engineering tools: ACIS SAT
/// bodies, BCF issue archives, Flat OPC packages, Asset Administration Shell
/// packages, PLM XML, STEP XML, QIF measurement plans, B2MML, JDF job
/// tickets, 3DXML, JT, Rhino 3DM and DWG drawings.
///
/// Only SAT is named by a file-name ending, tried after the systems biology
/// endings and before the XML tooling endings, where its hand-written check
/// stood; it has no extension arm of its own. The other formats are
/// selected by their extension alone, once no file-name check has matched,
/// exactly as their arms in the extension `match` of
/// [`SourceFormat::detect`] selected them.
const PRODUCT_DATA_FORMATS: &[FormatSpec] = &[
    FormatSpec {
        format: SourceFormat::Sat,
        name: "SAT",
        file_names: &[],
        suffixes: &[".sat"],
        extensions: &[],
        convert: crate::cad::sat::convert,
    },
    FormatSpec {
        format: SourceFormat::Bcfzip,
        name: "BCFZIP",
        file_names: &[],
        suffixes: &[],
        extensions: &["bcfzip"],
        convert: crate::document::bcf::convert,
    },
    FormatSpec {
        format: SourceFormat::FlatOpc,
        name: "FLAT-OPC",
        file_names: &[],
        suffixes: &[],
        extensions: &["flatopc", "fopc"],
        convert: crate::document::flatopc::convert,
    },
    FormatSpec {
        format: SourceFormat::Aasx,
        name: "AASX",
        file_names: &[],
        suffixes: &[],
        extensions: &["aasx"],
        convert: crate::document::aasx::convert,
    },
    FormatSpec {
        format: SourceFormat::PlmXml,
        name: "PLMXML",
        file_names: &[],
        suffixes: &[],
        extensions: &["plmxml"],
        convert: crate::document::plmxml::convert,
    },
    FormatSpec {
        format: SourceFormat::StepXml,
        name: "STEPXML",
        file_names: &[],
        suffixes: &[],
        extensions: &["stepxml", "stpx"],
        convert: crate::document::stepxml::convert,
    },
    FormatSpec {
        format: SourceFormat::Qif,
        name: "QIF",
        file_names: &[],
        suffixes: &[],
        extensions: &["qif"],
        convert: crate::document::qif::convert,
    },
    FormatSpec {
        format: SourceFormat::B2mml,
        name: "B2MML",
        file_names: &[],
        suffixes: &[],
        extensions: &["b2mml"],
        convert: crate::document::b2mml::convert,
    },
    FormatSpec {
        format: SourceFormat::Jdf,
        name: "JDF",
        file_names: &[],
        suffixes: &[],
        extensions: &["jdf", "jmf"],
        convert: crate::document::jdf::convert,
    },
    FormatSpec {
        format: SourceFormat::ThreeDXml,
        name: "3DXML",
        file_names: &[],
        suffixes: &[],
        extensions: &["3dxml"],
        convert: crate::document::threedxml::convert,
    },
    FormatSpec {
        format: SourceFormat::Jt,
        name: "JT",
        file_names: &[],
        suffixes: &[],
        extensions: &["jt"],
        convert: crate::document::jt::convert,
    },
    FormatSpec {
        format: SourceFormat::Rhino3dm,
        name: "3DM",
        file_names: &[],
        suffixes: &[],
        extensions: &["3dm"],
        convert: crate::document::rhino3dm::convert,
    },
    FormatSpec {
        format: SourceFormat::Dwg,
        name: "DWG",
        file_names: &[],
        suffixes: &[],
        extensions: &["dwg"],
        convert: crate::document::dwg::convert,
    },
];

/// Electronics design files: SPICE netlists, KiCad boards and schematics
/// in the current and the older format, LTspice and EAGLE schematics, and
/// IPC-2581 board data.
///
/// None of them is named by a file-name ending: each extension listed
/// selects its format alone, once no file-name check has matched, exactly
/// as its arm in the extension `match` of [`SourceFormat::detect`] selected
/// it. The older KiCad schematic, the EAGLE schematic and the LTspice
/// schematic list no extension, because the content of the file chooses
/// them: `.sch` and `.asc`, which is also a grid and an AsciiDoc text, are
/// decided by rules in [`EXTENSION_CONTENT_RULES`].
const ELECTRONICS_DESIGN_FORMATS: &[FormatSpec] = &[
    FormatSpec {
        format: SourceFormat::Spice,
        name: "SPICE",
        file_names: &[],
        suffixes: &[],
        extensions: &["cir", "sp", "spice", "ckt", "net"],
        convert: crate::cad::spice::convert,
    },
    FormatSpec {
        format: SourceFormat::KicadPcb,
        name: "KICAD PCB",
        file_names: &[],
        suffixes: &[],
        extensions: &["kicad_pcb"],
        convert: crate::cad::kicad::convert,
    },
    FormatSpec {
        format: SourceFormat::KicadSch,
        name: "KICAD SCH",
        file_names: &[],
        suffixes: &[],
        extensions: &["kicad_sch"],
        convert: crate::cad::kicad_sch_modern::convert,
    },
    FormatSpec {
        format: SourceFormat::KicadSchLegacy,
        name: "KICAD LEGACY SCH",
        file_names: &[],
        suffixes: &[],
        extensions: &[],
        convert: crate::cad::kicad_sch::convert,
    },
    FormatSpec {
        format: SourceFormat::EagleSch,
        name: "EAGLE SCH",
        file_names: &[],
        suffixes: &[],
        extensions: &[],
        convert: crate::cad::eagle::convert,
    },
    FormatSpec {
        format: SourceFormat::LtspiceAsc,
        name: "LTSPICE ASC",
        file_names: &[],
        suffixes: &[],
        extensions: &[],
        convert: crate::cad::ltspice::convert,
    },
    FormatSpec {
        format: SourceFormat::Ipc2581,
        name: "IPC2581",
        file_names: &[],
        suffixes: &[],
        extensions: &["ipc2581", "ipc-2581", "cvg"],
        convert: crate::document::ipc2581::convert,
    },
];

/// Meshes, decks and results of simulation codes: I-deas universal files,
/// SU2, OpenFOAM cases and fields, Tecplot, EnSight, PLOT3D, Ansys CDB,
/// Abaqus, Nastran bulk data and OP2 results, LS-DYNA, Medit, NetCDF and
/// Exodus II.
///
/// Only the OpenFOAM field is named by a file-name ending, tried after the
/// test report names and before the JSON record endings, where its
/// hand-written check stood; it has no extension arm of its own. The other
/// formats are selected by their extension alone, once no file-name check
/// has matched, exactly as their arms in the extension `match` of
/// [`SourceFormat::detect`] selected them. Where another format uses the
/// same extension, a rule in [`EXTENSION_CONTENT_RULES`] reads the file:
/// `.geo`, `.dat`, `.e` and `.key`. `.nc` stays in that `match`, because a
/// file that is not NetCDF is G-code there.
///
/// Most of these readers take an open file, so their converters open it
/// first. An EnSight file is read as a case when it is named `.case` and as
/// a geometry file otherwise, as before.
const SOLVER_DATA_FORMATS: &[FormatSpec] = &[
    FormatSpec {
        format: SourceFormat::Unv,
        name: "UNV",
        file_names: &[],
        suffixes: &[],
        extensions: &["unv"],
        convert: |input, options, sink| {
            let file = std::fs::File::open(input)?;
            crate::cad::simulation::convert_unv(file, options, sink)
        },
    },
    FormatSpec {
        format: SourceFormat::Su2,
        name: "SU2",
        file_names: &[],
        suffixes: &[],
        extensions: &["su2"],
        convert: |input, options, sink| {
            let file = std::fs::File::open(input)?;
            crate::cad::simulation::convert_su2(file, options, sink)
        },
    },
    FormatSpec {
        format: SourceFormat::OpenFoam,
        name: "OPENFOAM",
        file_names: &[],
        suffixes: &[],
        extensions: &["foam"],
        convert: crate::cad::simulation::convert_openfoam,
    },
    FormatSpec {
        format: SourceFormat::OpenFoamField,
        name: "OPENFOAM-FIELD",
        file_names: &[],
        suffixes: &[".foamfield", ".foam-field"],
        extensions: &[],
        convert: crate::cad::openfoam_field::convert,
    },
    FormatSpec {
        format: SourceFormat::Tecplot,
        name: "TECPLOT",
        file_names: &[],
        suffixes: &[],
        extensions: &["tec", "tecplot", "tp"],
        convert: |input, options, sink| {
            let file = std::fs::File::open(input)?;
            crate::cad::simulation::convert_tecplot(file, options, sink)
        },
    },
    FormatSpec {
        format: SourceFormat::Ensight,
        name: "ENSIGHT",
        file_names: &[],
        suffixes: &[],
        extensions: &["case"],
        convert: |input, options, sink| {
            let extension = input
                .extension()
                .and_then(|value| value.to_str())
                .unwrap_or_default();
            if extension.eq_ignore_ascii_case("case") {
                crate::cad::simulation::convert_ensight_case(input, options, sink)
            } else {
                let file = std::fs::File::open(input)?;
                crate::cad::simulation::convert_ensight_geometry(file, options, sink)
            }
        },
    },
    FormatSpec {
        format: SourceFormat::Plot3d,
        name: "PLOT3D",
        file_names: &[],
        suffixes: &[],
        extensions: &["p3d", "plot3d", "p3"],
        convert: |input, options, sink| {
            let file = std::fs::File::open(input)?;
            crate::cad::simulation::convert_plot3d(file, options, sink)
        },
    },
    FormatSpec {
        format: SourceFormat::Cdb,
        name: "CDB",
        file_names: &[],
        suffixes: &[],
        extensions: &["cdb"],
        convert: |input, options, sink| {
            let file = std::fs::File::open(input)?;
            crate::cad::simulation::convert_cdb(file, options, sink)
        },
    },
    FormatSpec {
        format: SourceFormat::Abaqus,
        name: "ABAQUS",
        file_names: &[],
        suffixes: &[],
        extensions: &["inp"],
        convert: |input, options, sink| {
            let file = std::fs::File::open(input)?;
            crate::cad::simulation::convert_abaqus(file, options, sink)
        },
    },
    FormatSpec {
        format: SourceFormat::Nastran,
        name: "NASTRAN",
        file_names: &[],
        suffixes: &[],
        extensions: &["bdf", "nas", "nastran"],
        convert: |input, options, sink| {
            let file = std::fs::File::open(input)?;
            crate::cad::simulation::convert_nastran(file, options, sink)
        },
    },
    FormatSpec {
        format: SourceFormat::Op2,
        name: "OP2",
        file_names: &[],
        suffixes: &[],
        extensions: &["op2"],
        convert: crate::document::op2::convert,
    },
    FormatSpec {
        format: SourceFormat::LsDyna,
        name: "LSDYNA",
        file_names: &[],
        suffixes: &[],
        extensions: &["k"],
        convert: |input, options, sink| {
            let file = std::fs::File::open(input)?;
            crate::cad::simulation::convert_lsdyna(file, options, sink)
        },
    },
    FormatSpec {
        format: SourceFormat::Medit,
        name: "MEDIT",
        file_names: &[],
        suffixes: &[],
        extensions: &["meshb", "medit"],
        convert: |input, options, sink| {
            let file = std::fs::File::open(input)?;
            crate::cad::simulation::convert_medit(file, options, sink)
        },
    },
    FormatSpec {
        format: SourceFormat::Netcdf,
        name: "NETCDF",
        file_names: &[],
        suffixes: &[],
        extensions: &["nc3", "cdf"],
        convert: crate::document::netcdf::convert,
    },
    FormatSpec {
        format: SourceFormat::Exodus,
        name: "EXODUS",
        file_names: &[],
        suffixes: &[],
        extensions: &["exo", "ex2", "ex2m", "exii"],
        convert: crate::document::netcdf::convert_exodus,
    },
];

/// Building models and scanned point clouds: IFC as STEP text, as XML and
/// as a ZIP archive, and E57, LAS, PCD, PTS, PTX and XYZ points.
///
/// None of them is named by a file-name ending: each extension listed
/// selects its format alone, once no file-name check has matched, exactly
/// as its arm in the extension `match` of [`SourceFormat::detect`] selected
/// it. `.ifc` is listed by no descriptor: a rule in
/// [`EXTENSION_CONTENT_RULES`] reads the file, which is ifcXML when it says
/// so and STEP text otherwise.
///
/// LAS and PCD are read by the shared CAD converter, which the other
/// formats of its arm in the converter dispatch still call. The readers of
/// IFC text, ifcXML, PTS, PTX and XYZ take an open file, so their
/// converters open it first.
const BUILDING_AND_POINT_CLOUD_FORMATS: &[FormatSpec] = &[
    FormatSpec {
        format: SourceFormat::Ifc,
        name: "IFC",
        file_names: &[],
        suffixes: &[],
        extensions: &[],
        convert: |input, options, sink| {
            let file = std::fs::File::open(input)?;
            crate::cad::ifc::convert(file, options, sink)
        },
    },
    FormatSpec {
        format: SourceFormat::IfcXml,
        name: "IFCXML",
        file_names: &[],
        suffixes: &[],
        extensions: &["ifcxml"],
        convert: |input, options, sink| {
            let file = std::fs::File::open(input)?;
            crate::cad::ifc::convert_ifcxml(file, options, sink)
        },
    },
    FormatSpec {
        format: SourceFormat::IfcZip,
        name: "IFCZIP",
        file_names: &[],
        suffixes: &[],
        extensions: &["ifczip"],
        convert: crate::cad::ifc::convert_ifczip,
    },
    FormatSpec {
        format: SourceFormat::E57,
        name: "E57",
        file_names: &[],
        suffixes: &[],
        extensions: &["e57"],
        convert: crate::cad::e57::convert,
    },
    FormatSpec {
        format: SourceFormat::Las,
        name: "LAS",
        file_names: &[],
        suffixes: &[],
        extensions: &["las", "laz"],
        convert: crate::cad::convert,
    },
    FormatSpec {
        format: SourceFormat::Pcd,
        name: "PCD",
        file_names: &[],
        suffixes: &[],
        extensions: &["pcd"],
        convert: crate::cad::convert,
    },
    FormatSpec {
        format: SourceFormat::Pts,
        name: "PTS",
        file_names: &[],
        suffixes: &[],
        extensions: &["pts"],
        convert: |input, options, sink| {
            let file = std::fs::File::open(input)?;
            crate::cad::pts::convert(file, options, sink)
        },
    },
    FormatSpec {
        format: SourceFormat::Ptx,
        name: "PTX",
        file_names: &[],
        suffixes: &[],
        extensions: &["ptx"],
        convert: |input, options, sink| {
            let file = std::fs::File::open(input)?;
            crate::cad::ptx::convert(file, options, sink)
        },
    },
    FormatSpec {
        format: SourceFormat::Xyz,
        name: "XYZ",
        file_names: &[],
        suffixes: &[],
        extensions: &["xyz"],
        convert: |input, options, sink| {
            let file = std::fs::File::open(input)?;
            crate::cad::xyz::convert(file, options, sink)
        },
    },
];

/// Defines the converter a descriptor in [`GATED_READER_FORMATS`] holds for
/// a format whose reader only some builds compile.
///
/// Where the condition holds, the converter is the reader. Where it does
/// not, converting reports what the build leaves out, in the words the
/// converter dispatch used before the format had a descriptor.
macro_rules! gated_converter {
    ($name:ident, $format:ident, $reader:path, $missing:literal, $condition:meta) => {
        #[cfg($condition)]
        fn $name(
            input: &Path,
            options: &ConvertOptions,
            sink: &mut dyn PageConsumer,
        ) -> Result<Vec<String>> {
            $reader(input, options, sink)
        }

        #[cfg(not($condition))]
        fn $name(_: &Path, _: &ConvertOptions, _: &mut dyn PageConsumer) -> Result<Vec<String>> {
            Err(Error::Unsupported(format!(
                concat!("{} input needs document-svg built ", $missing),
                SourceFormat::$format
            )))
        }
    };
}

gated_converter!(
    convert_eml,
    Eml,
    crate::document::eml::convert,
    "with the `mail` feature",
    feature = "mail"
);
gated_converter!(
    convert_emlx,
    Emlx,
    crate::document::emlx::convert,
    "with the `mail` feature",
    feature = "mail"
);
gated_converter!(
    convert_mbox,
    Mbox,
    crate::document::mbox::convert,
    "with the `mail` feature",
    feature = "mail"
);
gated_converter!(
    convert_mhtml,
    Mhtml,
    crate::document::mhtml::convert,
    "with the `mail` feature",
    feature = "mail"
);
gated_converter!(
    convert_sqlite,
    Sqlite,
    crate::document::sqlite::convert,
    "with the `sqlite` feature",
    all(feature = "sqlite", not(target_arch = "wasm32"))
);
gated_converter!(
    convert_geopackage,
    Geopackage,
    crate::geospatial::geopackage::convert,
    "with the `sqlite` feature",
    all(feature = "sqlite", not(target_arch = "wasm32"))
);
gated_converter!(
    convert_dicom_directory,
    DicomDir,
    crate::document::dicom::convert_directory,
    "with the `dicom` feature",
    all(feature = "dicom", not(target_arch = "wasm32"))
);
gated_converter!(
    convert_dicom_report,
    DicomSr,
    crate::document::dicom::convert,
    "with the `dicom` feature",
    all(feature = "dicom", not(target_arch = "wasm32"))
);
gated_converter!(
    convert_dicom,
    Dicom,
    crate::document::dicom::convert,
    "with the `dicom` feature",
    all(feature = "dicom", not(target_arch = "wasm32"))
);
gated_converter!(
    convert_legacy_visio,
    Vsd,
    crate::document::legacy_visio::convert,
    "for a native target",
    not(target_arch = "wasm32")
);
gated_converter!(
    convert_hdf5,
    Hdf5,
    crate::document::hdf5::convert_hdf5,
    "for a native target",
    not(target_arch = "wasm32")
);
gated_converter!(
    convert_cgns,
    Cgns,
    crate::document::hdf5::convert_cgns,
    "for a native target",
    not(target_arch = "wasm32")
);
gated_converter!(
    convert_jpeg2000,
    Jpeg2000,
    crate::document::jpeg2000::convert,
    "for a native target",
    not(target_arch = "wasm32")
);

/// Formats whose reader is compiled only into some builds: mail messages
/// need the `mail` feature, SQLite and GeoPackage the `sqlite` feature, DICOM
/// the `dicom` feature, and legacy Visio, HDF5, CGNS and JPEG 2000 a native
/// target. Each descriptor holds a converter defined by `gated_converter!`,
/// which is the reader where the build has it and otherwise reports what the
/// build leaves out, so the table itself is the same in every build.
///
/// A DICOMDIR and a DICOM structured report are named by the file name, at
/// the place their checks had after [`COMPOUND_ENDING_FORMATS`]. The
/// extensions listed select their format alone, exactly as their arms in the
/// extension `match` of [`SourceFormat::detect`] did. `.vsd`, `.dcm` and
/// `.dicom` stay in that `match`, because the content of the file decides
/// them or rejects the file.
const GATED_READER_FORMATS: &[FormatSpec] = &[
    FormatSpec {
        format: SourceFormat::Eml,
        name: "EML",
        file_names: &[],
        suffixes: &[],
        extensions: &["eml"],
        convert: convert_eml,
    },
    FormatSpec {
        format: SourceFormat::Emlx,
        name: "EMLX",
        file_names: &[],
        suffixes: &[],
        extensions: &["emlx"],
        convert: convert_emlx,
    },
    FormatSpec {
        format: SourceFormat::Mbox,
        name: "MBOX",
        file_names: &[],
        suffixes: &[],
        extensions: &["mbox"],
        convert: convert_mbox,
    },
    FormatSpec {
        format: SourceFormat::Mhtml,
        name: "MHTML",
        file_names: &[],
        suffixes: &[],
        extensions: &["mht", "mhtml"],
        convert: convert_mhtml,
    },
    FormatSpec {
        format: SourceFormat::Sqlite,
        name: "SQLITE",
        file_names: &[],
        suffixes: &[],
        extensions: &["sqlite", "sqlite3", "db"],
        convert: convert_sqlite,
    },
    FormatSpec {
        format: SourceFormat::Geopackage,
        name: "GEOPACKAGE",
        file_names: &[],
        suffixes: &[],
        extensions: &["gpkg"],
        convert: convert_geopackage,
    },
    FormatSpec {
        format: SourceFormat::DicomDir,
        name: "DICOMDIR",
        file_names: &["dicomdir"],
        suffixes: &[".dicomdir"],
        extensions: &[],
        convert: convert_dicom_directory,
    },
    FormatSpec {
        format: SourceFormat::DicomSr,
        name: "DICOM SR",
        file_names: &[],
        suffixes: &[".dicom-sr", ".dicom-sr.dcm", ".sr.dcm"],
        extensions: &["dicom-sr", "sr"],
        convert: convert_dicom_report,
    },
    FormatSpec {
        format: SourceFormat::Dicom,
        name: "DICOM",
        file_names: &[],
        suffixes: &[],
        extensions: &[],
        convert: convert_dicom,
    },
    FormatSpec {
        format: SourceFormat::Vsd,
        name: "VSD",
        file_names: &[],
        suffixes: &[],
        extensions: &["vss", "vst", "vsw"],
        convert: convert_legacy_visio,
    },
    FormatSpec {
        format: SourceFormat::Hdf5,
        name: "HDF5",
        file_names: &[],
        suffixes: &[],
        extensions: &["h5", "hdf5", "hdf", "h5part"],
        convert: convert_hdf5,
    },
    FormatSpec {
        format: SourceFormat::Cgns,
        name: "CGNS",
        file_names: &[],
        suffixes: &[],
        extensions: &["cgns"],
        convert: convert_cgns,
    },
    FormatSpec {
        format: SourceFormat::Jpeg2000,
        name: "JPEG2000",
        file_names: &[],
        suffixes: &[],
        extensions: &["jp2", "j2k", "j2c", "jpc", "jpx"],
        convert: convert_jpeg2000,
    },
];

/// CAD drawings, fabrication files and 3D models: DXF, Gerber, HPGL, G-code,
/// Excellon, STL, STEP, the SXF drawings (P21 and SFC), OBJ, PLY, 3MF, glTF,
/// COLLADA, X3D, VRML, IGES, simulation meshes (Gmsh and VTK), OpenSCAD, AMF
/// and OFF.
///
/// They have no file-name endings. The extensions listed select their format
/// alone, exactly as their arms in the extension `match` of
/// [`SourceFormat::detect`] did. Three extensions stay out of the
/// descriptors, because the content of the file decides them: `.stc` (a
/// StarOffice Calc template or a Gerber layer) and the Part 21 extensions
/// `.step`, `.stp`, `.p21` and `.stpnc` (an SFC drawing, an SXF drawing or a
/// STEP model) keep their arms in that `match`, and `.nc` (NetCDF or G-code)
/// is a rule in [`EXTENSION_CONTENT_RULES`]. STEP and SXF therefore list no
/// extension.
///
/// Most of the descriptors hold [`crate::cad::convert`], the converter their
/// shared arm in the dispatch called; it picks the reader by the extension
/// of the file, or by its content when the extension says nothing.
const CAD_AND_MODEL_FORMATS: &[FormatSpec] = &[
    FormatSpec {
        format: SourceFormat::Dxf,
        name: "DXF",
        file_names: &[],
        suffixes: &[],
        extensions: &["dxf"],
        convert: crate::cad::convert,
    },
    FormatSpec {
        format: SourceFormat::Gerber,
        name: "GERBER",
        file_names: &[],
        suffixes: &[],
        extensions: &[
            "gbr", "gerber", "gtl", "gbl", "gts", "gbs", "gto", "gbo", "gko", "gm1", "gm2", "art",
            "pho", "cmp", "sol", "sts",
        ],
        convert: crate::cad::convert,
    },
    FormatSpec {
        format: SourceFormat::Hpgl,
        name: "HPGL",
        file_names: &[],
        suffixes: &[],
        extensions: &["plt", "hpgl", "hpg", "gl2", "prn"],
        convert: crate::cad::convert,
    },
    FormatSpec {
        format: SourceFormat::Gcode,
        name: "GCODE",
        file_names: &[],
        suffixes: &[],
        extensions: &["gcode", "ngc", "tap", "gco", "cnc"],
        convert: crate::cad::convert,
    },
    FormatSpec {
        format: SourceFormat::Excellon,
        name: "EXCELLON",
        file_names: &[],
        suffixes: &[],
        extensions: &["drl", "drd", "xln", "exc"],
        convert: crate::cad::convert,
    },
    FormatSpec {
        format: SourceFormat::Stl,
        name: "STL",
        file_names: &[],
        suffixes: &[],
        extensions: &["stl"],
        convert: crate::cad::convert,
    },
    FormatSpec {
        format: SourceFormat::Step,
        name: "STEP",
        file_names: &[],
        suffixes: &[],
        extensions: &[],
        convert: crate::cad::convert,
    },
    FormatSpec {
        format: SourceFormat::Sxf,
        name: "SXF",
        file_names: &[],
        suffixes: &[],
        extensions: &[],
        convert: crate::cad::sxf::convert,
    },
    FormatSpec {
        format: SourceFormat::Sfc,
        name: "SXF (SFC)",
        file_names: &[],
        suffixes: &[],
        extensions: &["sfc"],
        convert: crate::cad::sxf::sfc::convert,
    },
    FormatSpec {
        format: SourceFormat::Obj,
        name: "OBJ",
        file_names: &[],
        suffixes: &[],
        extensions: &["obj"],
        convert: crate::cad::convert,
    },
    FormatSpec {
        format: SourceFormat::Ply,
        name: "PLY",
        file_names: &[],
        suffixes: &[],
        extensions: &["ply"],
        convert: crate::cad::convert,
    },
    FormatSpec {
        format: SourceFormat::ThreeMf,
        name: "3MF",
        file_names: &[],
        suffixes: &[],
        extensions: &["3mf"],
        convert: crate::cad::convert,
    },
    FormatSpec {
        format: SourceFormat::Gltf,
        name: "GLTF",
        file_names: &[],
        suffixes: &[],
        extensions: &["gltf", "glb"],
        convert: crate::cad::convert,
    },
    FormatSpec {
        format: SourceFormat::Collada,
        name: "COLLADA",
        file_names: &[],
        suffixes: &[],
        extensions: &["dae"],
        convert: crate::cad::convert,
    },
    FormatSpec {
        format: SourceFormat::X3d,
        name: "X3D",
        file_names: &[],
        suffixes: &[],
        extensions: &["x3d"],
        convert: crate::cad::convert,
    },
    FormatSpec {
        format: SourceFormat::Vrml,
        name: "VRML",
        file_names: &[],
        suffixes: &[],
        extensions: &["wrl", "vrml"],
        convert: |input, options, sink| {
            let file = std::fs::File::open(input)?;
            crate::cad::vrml::convert(file, options, sink)
        },
    },
    FormatSpec {
        format: SourceFormat::Iges,
        name: "IGES",
        file_names: &[],
        suffixes: &[],
        extensions: &["iges", "igs"],
        convert: crate::cad::convert,
    },
    FormatSpec {
        format: SourceFormat::Simulation,
        name: "SIMULATION",
        file_names: &[],
        suffixes: &[],
        extensions: &["msh", "vtk", "vtu", "vtp", "vti", "vtr", "vts"],
        convert: crate::cad::convert,
    },
    FormatSpec {
        format: SourceFormat::OpenScad,
        name: "OPENSCAD",
        file_names: &[],
        suffixes: &[],
        extensions: &["scad"],
        convert: crate::document::openscad::convert,
    },
    FormatSpec {
        format: SourceFormat::Amf,
        name: "AMF",
        file_names: &[],
        suffixes: &[],
        extensions: &["amf"],
        convert: crate::cad::amf::convert,
    },
    FormatSpec {
        format: SourceFormat::Off,
        name: "OFF",
        file_names: &[],
        suffixes: &[],
        extensions: &["off"],
        convert: |input, options, sink| {
            let file = std::fs::File::open(input)?;
            crate::cad::off::convert(file, options, sink)
        },
    },
];

/// Formats that share an extension with another format, so the content of
/// the file chooses between them ([`EXTENSION_CONTENT_RULES`]): GeoJSON and
/// GeoJSON text sequences, GeoRSS and plain feeds, geographic GML and graph
/// GML, and vCard and VCF variant calls.
///
/// They have no file-name endings. The extensions listed here belong to one
/// format alone (`.geojsons` and its spellings, `.vcard`) and are looked up
/// once no file-name check and no other extension arm of
/// [`SourceFormat::detect`] has decided.
const SHARED_EXTENSION_FORMATS: &[FormatSpec] = &[
    FormatSpec {
        format: SourceFormat::GeoJson,
        name: "GEOJSON",
        file_names: &[],
        suffixes: &[],
        extensions: &[],
        convert: crate::geospatial::geojson::convert,
    },
    FormatSpec {
        format: SourceFormat::GeoJsonSeq,
        name: "GEOJSONSEQ",
        file_names: &[],
        suffixes: &[],
        extensions: &["geojsons", "geojsonseq", "geojson-seq", "geojsonl"],
        convert: crate::geospatial::geojson_seq::convert,
    },
    FormatSpec {
        format: SourceFormat::GeoRss,
        name: "GEORSS",
        file_names: &[],
        suffixes: &[],
        extensions: &[],
        convert: crate::geospatial::georss::convert,
    },
    FormatSpec {
        format: SourceFormat::Feed,
        name: "FEED",
        file_names: &[],
        suffixes: &[],
        extensions: &[],
        convert: crate::document::feed::convert,
    },
    FormatSpec {
        format: SourceFormat::Gml,
        name: "GML",
        file_names: &[],
        suffixes: &[],
        extensions: &[],
        convert: crate::geospatial::gml::convert,
    },
    FormatSpec {
        format: SourceFormat::GraphGml,
        name: "GRAPH GML",
        file_names: &[],
        suffixes: &[],
        extensions: &[],
        convert: crate::document::gml_graph::convert,
    },
    FormatSpec {
        format: SourceFormat::Vcard,
        name: "VCARD",
        file_names: &[],
        suffixes: &[],
        extensions: &["vcard"],
        convert: crate::document::vcard::convert,
    },
    FormatSpec {
        format: SourceFormat::Vcf,
        name: "VCF",
        file_names: &[],
        suffixes: &[],
        extensions: &[],
        convert: crate::document::vcf::convert,
    },
];

/// Every family of descriptors.
const FORMAT_FAMILIES: &[&[FormatSpec]] = &[
    JSON_RECORD_FORMATS,
    LIBRARY_RECORD_FORMATS,
    ASAM_OPENX_FORMATS,
    ARCHIVAL_DESCRIPTION_FORMATS,
    XML_TOOLING_FORMATS,
    WEB_SERVICE_FORMATS,
    SYSTEMS_BIOLOGY_FORMATS,
    PUBLISHING_EXCHANGE_FORMATS,
    EXCHANGE_RECORD_FORMATS,
    ENGINEERING_DATA_FORMATS,
    BIOINFORMATICS_FORMATS,
    MAIL_AND_CALENDAR_FORMATS,
    GEOSPATIAL_FORMATS,
    LINKED_DATA_FORMATS,
    PROCESS_MODEL_FORMATS,
    CHEMICAL_STRUCTURE_FORMATS,
    AUTHORING_MARKUP_FORMATS,
    REFERENCE_AND_TRANSLATION_FORMATS,
    SETTINGS_AND_TABLE_FORMATS,
    THREAT_INTELLIGENCE_FORMATS,
    STANDARD_DOCUMENT_FORMATS,
    CITY_MODEL_FORMATS,
    COMPOUND_ENDING_FORMATS,
    TEST_REPORT_FORMATS,
    BUILD_REPORT_FORMATS,
    GENOME_ANNOTATION_FORMATS,
    SUBTITLE_FORMATS,
    OFFICE_DOCUMENT_FORMATS,
    OPEN_DOCUMENT_FORMATS,
    BOOK_AND_MARKUP_FORMATS,
    PDF_AND_PRINT_FORMATS,
    DIAGRAM_FORMATS,
    IMAGE_FORMATS,
    DATA_DOCUMENT_FORMATS,
    PRODUCT_DATA_FORMATS,
    ELECTRONICS_DESIGN_FORMATS,
    SOLVER_DATA_FORMATS,
    BUILDING_AND_POINT_CLOUD_FORMATS,
    GATED_READER_FORMATS,
    CAD_AND_MODEL_FORMATS,
    SHARED_EXTENSION_FORMATS,
];

/// The descriptor of `format`. Every format has one; a test checks that
/// against the variants of [`SourceFormat`].
fn format_spec(format: SourceFormat) -> Option<&'static FormatSpec> {
    FORMAT_FAMILIES
        .iter()
        .flat_map(|family| family.iter())
        .find(|spec| spec.format == format)
}

/// The first format in `family` that `file_name`, already in lower case,
/// selects: it is one of the format's whole file names or ends with one of
/// its endings.
#[cfg(not(target_arch = "wasm32"))]
fn format_of_file_name(family: &[FormatSpec], file_name: &str) -> Option<SourceFormat> {
    family
        .iter()
        .find(|spec| {
            spec.file_names.contains(&file_name)
                || spec
                    .suffixes
                    .iter()
                    .any(|suffix| file_name.ends_with(suffix))
        })
        .map(|spec| spec.format)
}

/// The format whose descriptor lists the lower-case `extension`.
#[cfg(not(target_arch = "wasm32"))]
fn format_of_extension(extension: &str) -> Option<SourceFormat> {
    FORMAT_FAMILIES
        .iter()
        .flat_map(|family| family.iter())
        .find(|spec| spec.extensions.contains(&extension))
        .map(|spec| spec.format)
}

/// The extensions the arms of the `match` in [`SourceFormat::detect`] decide
/// by hand. A test reads the arms from this file and checks the list.
#[cfg(all(not(target_arch = "wasm32"), any(test, feature = "format-plugins")))]
const HAND_WRITTEN_EXTENSIONS: &[&str] = &[
    "dot", "yaml", "yml", "vsd", "xml", "stc", "step", "stp", "p21", "stpnc", "p2z", "sfz", "dcm",
    "dicom", "odf", "json",
];

/// Why the lower-case `extension` belongs to the built-in formats, or `None`
/// when no built-in file-name check, descriptor, content rule or
/// hand-written arm of [`SourceFormat::detect`] uses it. An external format
/// may register only an extension that gets `None`.
#[cfg(all(feature = "format-plugins", not(target_arch = "wasm32")))]
pub(crate) fn built_in_use_of_extension(extension: &str) -> Option<String> {
    let dotted = format!(".{extension}");
    for spec in FORMAT_FAMILIES.iter().flat_map(|family| family.iter()) {
        if spec.extensions.contains(&extension) {
            return Some(format!("it is an extension of {}", spec.name));
        }
        if spec
            .suffixes
            .iter()
            .chain(spec.file_names)
            .any(|name| name.ends_with(&dotted))
        {
            return Some(format!("a file name of {} ends with it", spec.name));
        }
    }
    if EXTENSION_CONTENT_RULES
        .iter()
        .any(|rule| rule.extensions.contains(&extension))
    {
        return Some("the content of the file chooses between built-in formats".into());
    }
    if HAND_WRITTEN_EXTENSIONS.contains(&extension) {
        return Some("built-in detection reads the file to choose its format".into());
    }
    if crate::document::plaintext::is_plain_text_name(&format!("file{dotted}"), extension) {
        return Some("it is read as plain text".into());
    }
    None
}

/// The built-in format whose name in reports (`"pdf"`, `"json-api"`) is
/// `id`.
#[cfg(all(feature = "format-plugins", not(target_arch = "wasm32")))]
pub(crate) fn built_in_format_named(id: &str) -> Option<SourceFormat> {
    FORMAT_FAMILIES
        .iter()
        .flat_map(|family| family.iter())
        .map(|spec| spec.format)
        .find(|format| {
            serde_json::to_value(format)
                .ok()
                .and_then(|value| value.as_str().map(|name| name == id))
                .unwrap_or(false)
        })
}

/// Converts `input` with the converter in the descriptor of `format`.
#[cfg(not(target_arch = "wasm32"))]
fn convert_with_spec(
    format: SourceFormat,
    input: &Path,
    options: &ConvertOptions,
    sink: &mut dyn PageConsumer,
) -> Result<Vec<String>> {
    let spec = format_spec(format)
        .ok_or_else(|| Error::Unsupported(format!("no converter is registered for {format:?}")))?;
    (spec.convert)(input, options, sink)
}

/// A check on the bounded prefix that [`read_format_prefix`] returns and the
/// format it picks.
#[cfg(not(target_arch = "wasm32"))]
type PrefixSniffer = (fn(&[u8]) -> bool, SourceFormat);

/// The format of the first check in `sniffers` that `prefix` passes.
#[cfg(not(target_arch = "wasm32"))]
fn sniff_prefix(sniffers: &[PrefixSniffer], prefix: &[u8]) -> Option<SourceFormat> {
    sniffers
        .iter()
        .find(|(matches, _)| matches(prefix))
        .map(|&(_, format)| format)
}

/// An extension that more than one format uses: the content of the file
/// chooses the format.
#[cfg(not(target_arch = "wasm32"))]
struct ExtensionContentRule {
    /// Lower-case extensions, without the dot, that the rule decides.
    extensions: &'static [&'static str],
    /// Checks on the bounded prefix that [`read_format_prefix`] returns,
    /// tried in this order: the first one that passes gives the format.
    checks: &'static [PrefixSniffer],
    /// The format when no check passes. `None` leaves the file to the
    /// content sniffing that a file without an extension gets.
    otherwise: Option<SourceFormat>,
}

/// The extensions whose format the content chooses, for the formats that
/// have descriptors. They are looked up once no file-name check and no
/// extension arm of [`SourceFormat::detect`] has decided; no extension is in
/// two rules or in a descriptor.
#[cfg(not(target_arch = "wasm32"))]
const EXTENSION_CONTENT_RULES: &[ExtensionContentRule] = &[
    ExtensionContentRule {
        extensions: &["geojson"],
        checks: &[(
            crate::geospatial::geojson_seq::looks_like_rfc8142_prefix,
            SourceFormat::GeoJsonSeq,
        )],
        otherwise: Some(SourceFormat::GeoJson),
    },
    ExtensionContentRule {
        extensions: &["rss", "atom", "georss"],
        checks: &[(
            crate::geospatial::georss::looks_like_georss_prefix,
            SourceFormat::GeoRss,
        )],
        otherwise: Some(SourceFormat::Feed),
    },
    ExtensionContentRule {
        extensions: &["gml"],
        checks: &[
            (
                crate::document::citygml::looks_like_prefix,
                SourceFormat::CityGml,
            ),
            (
                crate::document::gml_graph::looks_like_prefix,
                SourceFormat::GraphGml,
            ),
        ],
        otherwise: Some(SourceFormat::Gml),
    },
    ExtensionContentRule {
        extensions: &["info", "lcov"],
        checks: &[(crate::document::lcov::looks_like_prefix, SourceFormat::Lcov)],
        otherwise: None,
    },
    ExtensionContentRule {
        extensions: &["vcf"],
        checks: &[(crate::document::vcf::looks_like_prefix, SourceFormat::Vcf)],
        otherwise: Some(SourceFormat::Vcard),
    },
    ExtensionContentRule {
        extensions: &["sch"],
        checks: &[
            (
                crate::cad::kicad_sch::looks_like_prefix,
                SourceFormat::KicadSchLegacy,
            ),
            (crate::cad::eagle::looks_like_prefix, SourceFormat::EagleSch),
        ],
        otherwise: None,
    },
    ExtensionContentRule {
        extensions: &["geo"],
        checks: &[(
            crate::cad::simulation::looks_like_ensight_prefix,
            SourceFormat::Ensight,
        )],
        otherwise: None,
    },
    // `.dat` is used by many unrelated binary and text formats; it is
    // claimed only after the conservative UniProt and Tecplot checks.
    ExtensionContentRule {
        extensions: &["dat"],
        checks: &[
            (
                crate::document::uniprot::looks_like_prefix,
                SourceFormat::Uniprot,
            ),
            (
                crate::cad::simulation::looks_like_tecplot_prefix,
                SourceFormat::Tecplot,
            ),
        ],
        otherwise: None,
    },
    ExtensionContentRule {
        extensions: &["e"],
        checks: &[(
            crate::document::netcdf::looks_like_prefix,
            SourceFormat::Exodus,
        )],
        otherwise: None,
    },
    // A Keynote presentation is a ZIP package; any other `.key` file is an
    // LS-DYNA keyword deck.
    ExtensionContentRule {
        extensions: &["key"],
        checks: &[(
            |prefix| prefix.starts_with(b"PK\x03\x04"),
            SourceFormat::Iwork,
        )],
        otherwise: Some(SourceFormat::LsDyna),
    },
    ExtensionContentRule {
        extensions: &["ifc"],
        checks: &[(
            crate::cad::ifc::looks_like_ifcxml_prefix,
            SourceFormat::IfcXml,
        )],
        otherwise: Some(SourceFormat::Ifc),
    },
    ExtensionContentRule {
        extensions: &["asc"],
        checks: &[
            (
                crate::geospatial::ascii_grid::looks_like_prefix,
                SourceFormat::EsriAsciiGrid,
            ),
            (
                crate::cad::ltspice::looks_like_prefix,
                SourceFormat::LtspiceAsc,
            ),
        ],
        otherwise: Some(SourceFormat::Asciidoc),
    },
    // A NetCDF classic file starts with its magic number; any other `.nc`
    // file is a G-code program for a machine tool.
    ExtensionContentRule {
        extensions: &["nc"],
        checks: &[(
            crate::document::netcdf::looks_like_prefix,
            SourceFormat::Netcdf,
        )],
        otherwise: Some(SourceFormat::Gcode),
    },
];

/// The format that the content of `path` chooses for the lower-case
/// `extension`, when a rule in [`EXTENSION_CONTENT_RULES`] decides that
/// extension. The file is read only then.
#[cfg(not(target_arch = "wasm32"))]
fn format_of_extension_and_content(extension: &str, path: &Path) -> Result<Option<SourceFormat>> {
    let Some(rule) = EXTENSION_CONTENT_RULES
        .iter()
        .find(|rule| rule.extensions.contains(&extension))
    else {
        return Ok(None);
    };
    let prefix = read_format_prefix(path)?;
    Ok(sniff_prefix(rule.checks, &prefix).or(rule.otherwise))
}

/// A check on the bounded prefix of an XML file and the format it picks.
#[cfg(not(target_arch = "wasm32"))]
type XmlRootSniffer = PrefixSniffer;

/// Root-element checks for XML vocabularies, in the order they are tried.
///
/// A `.xml` file is matched against this list first, and a file whose
/// extension says nothing is matched against the same list while its
/// content is sniffed, so the two paths cannot drift apart. Each check looks
/// only at the bounded prefix that [`read_format_prefix`] returns.
#[cfg(not(target_arch = "wasm32"))]
const XML_ROOT_SNIFFERS: &[XmlRootSniffer] = &[
    (
        crate::document::ipc2581::looks_like_prefix,
        SourceFormat::Ipc2581,
    ),
    (
        crate::document::flatopc::looks_like_prefix,
        SourceFormat::FlatOpc,
    ),
    (
        crate::document::fhir_xml::looks_like_prefix,
        SourceFormat::FhirXml,
    ),
    (crate::document::tmx::looks_like_prefix, SourceFormat::Tmx),
    (crate::document::tbx::looks_like_prefix, SourceFormat::Tbx),
    (
        crate::document::gbxml::looks_like_prefix,
        SourceFormat::GbXml,
    ),
    (
        crate::document::oaipmh::looks_like_prefix,
        SourceFormat::OaiPmh,
    ),
    (crate::document::onix::looks_like_prefix, SourceFormat::Onix),
    (crate::document::xpdl::looks_like_prefix, SourceFormat::Xpdl),
    (crate::document::cda::looks_like_prefix, SourceFormat::Cda),
    (
        crate::document::iso20022::looks_like_prefix,
        SourceFormat::Iso20022,
    ),
    (crate::document::sbml::looks_like_prefix, SourceFormat::Sbml),
    (
        crate::document::cellml::looks_like_prefix,
        SourceFormat::Cellml,
    ),
    (
        crate::document::ocel_xml::looks_like_prefix,
        SourceFormat::OcelXml,
    ),
    (
        crate::document::sedml::looks_like_prefix,
        SourceFormat::Sedml,
    ),
    (
        crate::document::sbgnml::looks_like_prefix,
        SourceFormat::Sbgnml,
    ),
    (crate::document::xdmf::looks_like_prefix, SourceFormat::Xdmf),
    (crate::document::pvd::looks_like_prefix, SourceFormat::Pvd),
    (
        crate::document::abiword::looks_like_prefix,
        SourceFormat::Abiword,
    ),
    (
        crate::document::neuroml::looks_like_prefix,
        SourceFormat::Neuroml,
    ),
    (
        crate::document::biopax::looks_like_prefix,
        SourceFormat::Biopax,
    ),
    (crate::document::xsd::looks_like_prefix, SourceFormat::Xsd),
    (crate::document::xslt::looks_like_prefix, SourceFormat::Xslt),
    (
        crate::document::xslfo::looks_like_prefix,
        SourceFormat::XslFo,
    ),
    (
        crate::document::xproc::looks_like_prefix,
        SourceFormat::Xproc,
    ),
    (crate::document::wadl::looks_like_prefix, SourceFormat::Wadl),
    (
        crate::document::opensearch::looks_like_prefix,
        SourceFormat::OpenSearch,
    ),
    (crate::document::saml::looks_like_prefix, SourceFormat::Saml),
    (
        crate::document::xacml::looks_like_prefix,
        SourceFormat::Xacml,
    ),
    (
        crate::document::cyclonedx::looks_like_xml_prefix,
        SourceFormat::CycloneDx,
    ),
    (
        crate::document::msproject::looks_like_project_xml_prefix,
        SourceFormat::ProjectXml,
    ),
    (
        crate::document::junit::looks_like_prefix,
        SourceFormat::Junit,
    ),
    (
        crate::document::coverage::looks_like_prefix,
        SourceFormat::Coverage,
    ),
];

/// The first XML vocabulary in [`XML_ROOT_SNIFFERS`] whose root element
/// `prefix` starts with.
#[cfg(not(target_arch = "wasm32"))]
fn sniff_xml_root(prefix: &[u8]) -> Option<SourceFormat> {
    sniff_prefix(XML_ROOT_SNIFFERS, prefix)
}

/// How a content check looks at a file: at the bounded prefix that
/// [`read_format_prefix`] returns, or at the prefix and the file itself.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone, Copy)]
enum Sniff {
    Prefix(fn(&[u8]) -> bool),
    PrefixAndFile(fn(&[u8], &Path) -> bool),
}

/// A content check and the format it picks.
#[cfg(not(target_arch = "wasm32"))]
type ContentSniffer = (Sniff, SourceFormat);

/// Structured data documents, in the order they are tried when the
/// extension says nothing: JSON and JSON-sequence vocabularies (APIs, logs,
/// SBOMs, threat feeds, schemas), web archives, genome tracks, and graph,
/// process and model XML that the root-element table does not cover.
///
/// The order matters where vocabularies overlap: TopoJSON and GeoJSON text
/// sequences are tried before plain JSON sequences, Kubernetes JSON before
/// Compose as on the `.json` path, every specific JSON vocabulary before
/// JSON-LD, and plain GeoJSON last.
#[cfg(not(target_arch = "wasm32"))]
const DATA_DOCUMENT_SNIFFERS: &[ContentSniffer] = &[
    (
        Sniff::Prefix(crate::geospatial::topojson::looks_like_topojson_prefix),
        SourceFormat::TopoJson,
    ),
    (
        Sniff::Prefix(crate::geospatial::geojson_seq::looks_like_rfc8142_prefix),
        SourceFormat::GeoJsonSeq,
    ),
    (
        Sniff::Prefix(crate::document::json_seq::looks_like_prefix),
        SourceFormat::JsonSeq,
    ),
    (
        Sniff::Prefix(crate::document::har::looks_like_prefix),
        SourceFormat::Har,
    ),
    (Sniff::PrefixAndFile(looks_like_warc), SourceFormat::Warc),
    (
        Sniff::Prefix(crate::document::postman::looks_like_prefix),
        SourceFormat::Postman,
    ),
    (
        Sniff::Prefix(crate::document::kubernetes::looks_like_json_prefix),
        SourceFormat::Kubernetes,
    ),
    (
        Sniff::Prefix(crate::document::compose::looks_like_json_prefix),
        SourceFormat::Compose,
    ),
    (
        Sniff::Prefix(crate::document::sarif::looks_like_prefix),
        SourceFormat::Sarif,
    ),
    (
        Sniff::Prefix(crate::document::terraform::looks_like_prefix),
        SourceFormat::TerraformPlan,
    ),
    (
        Sniff::Prefix(crate::document::cyclonedx::looks_like_json_prefix),
        SourceFormat::CycloneDx,
    ),
    (
        Sniff::Prefix(crate::document::spdx::looks_like_prefix),
        SourceFormat::Spdx,
    ),
    (
        Sniff::Prefix(crate::document::stix::looks_like_prefix),
        SourceFormat::StixJson,
    ),
    (
        Sniff::Prefix(crate::document::taxii::looks_like_prefix),
        SourceFormat::TaxiiJson,
    ),
    (
        Sniff::Prefix(crate::document::spdx::looks_like_tag_prefix),
        SourceFormat::Spdx,
    ),
    (
        Sniff::Prefix(crate::document::protobuf::looks_like_prefix),
        SourceFormat::Protobuf,
    ),
    (
        Sniff::Prefix(crate::document::graphql::looks_like_prefix),
        SourceFormat::Graphql,
    ),
    (
        Sniff::Prefix(crate::document::openapi::looks_like_json_prefix),
        SourceFormat::Openapi,
    ),
    (
        Sniff::Prefix(crate::document::asyncapi::looks_like_json_prefix),
        SourceFormat::Asyncapi,
    ),
    (
        Sniff::Prefix(crate::document::jsonschema::looks_like_json_prefix),
        SourceFormat::JsonSchema,
    ),
    (
        Sniff::Prefix(crate::document::arff::looks_like_prefix),
        SourceFormat::Arff,
    ),
    (
        Sniff::Prefix(crate::document::bed::looks_like_bedgraph_prefix),
        SourceFormat::BedGraph,
    ),
    (
        Sniff::Prefix(crate::document::bed::looks_like_bed_prefix),
        SourceFormat::Bed,
    ),
    (
        Sniff::Prefix(crate::document::jsonld::looks_like_prefix),
        SourceFormat::JsonLd,
    ),
    (
        Sniff::Prefix(crate::document::graphml::looks_like_prefix),
        SourceFormat::Graphml,
    ),
    (
        Sniff::Prefix(crate::document::gexf::looks_like_prefix),
        SourceFormat::Gexf,
    ),
    (
        Sniff::Prefix(crate::document::xgmml::looks_like_prefix),
        SourceFormat::Xgmml,
    ),
    (
        Sniff::Prefix(crate::document::bpmn::looks_like_prefix),
        SourceFormat::Bpmn,
    ),
    (
        Sniff::Prefix(crate::document::dmn::looks_like_prefix),
        SourceFormat::Dmn,
    ),
    (
        Sniff::Prefix(crate::document::cmmn::looks_like_prefix),
        SourceFormat::Cmmn,
    ),
    (
        Sniff::Prefix(crate::document::reqif::looks_like_prefix),
        SourceFormat::Reqif,
    ),
    (
        Sniff::Prefix(crate::document::xmi::looks_like_prefix),
        SourceFormat::Xmi,
    ),
    (
        Sniff::Prefix(crate::cad::ifc::looks_like_ifcxml_prefix),
        SourceFormat::IfcXml,
    ),
    (Sniff::Prefix(looks_like_geojson), SourceFormat::GeoJson),
];

/// YAML vocabularies, tried in this order once a text file is not XML.
#[cfg(not(target_arch = "wasm32"))]
const YAML_DOCUMENT_SNIFFERS: &[ContentSniffer] = &[
    (
        Sniff::Prefix(crate::document::kubernetes::looks_like_yaml_prefix),
        SourceFormat::Kubernetes,
    ),
    (
        Sniff::Prefix(crate::document::compose::looks_like_yaml_prefix),
        SourceFormat::Compose,
    ),
    (
        Sniff::Prefix(crate::document::github_actions::looks_like_yaml_prefix),
        SourceFormat::GithubActions,
    ),
    (
        Sniff::Prefix(crate::document::openapi::looks_like_yaml_prefix),
        SourceFormat::Openapi,
    ),
    (
        Sniff::Prefix(crate::document::asyncapi::looks_like_yaml_prefix),
        SourceFormat::Asyncapi,
    ),
    (
        Sniff::Prefix(crate::document::jsonschema::looks_like_yaml_prefix),
        SourceFormat::JsonSchema,
    ),
];

/// The vocabularies a `.json` file is checked for, in this order. A file
/// that matches none is then checked against [`JSON_DIAGRAM_SNIFFERS`] and
/// is otherwise plain JSON.
///
/// This order is not the one a file without an extension is sniffed in
/// ([`DATA_DOCUMENT_SNIFFERS`], then [`JSON_RECORD_SNIFFERS`]): keeping it
/// keeps the detection of `.json` files as it was. The API descriptions are
/// tried in the same order on both paths (OpenAPI, AsyncAPI, JSON Schema),
/// and the JSON Schema check refuses a document with a root `openapi`,
/// `swagger` or `asyncapi` key, so neither order lets a schema hint win.
#[cfg(not(target_arch = "wasm32"))]
const JSON_FILE_SNIFFERS: &[PrefixSniffer] = &[
    (
        crate::document::postman::looks_like_prefix,
        SourceFormat::Postman,
    ),
    (
        crate::document::kubernetes::looks_like_json_prefix,
        SourceFormat::Kubernetes,
    ),
    (
        crate::document::compose::looks_like_json_prefix,
        SourceFormat::Compose,
    ),
    (
        crate::document::sarif::looks_like_prefix,
        SourceFormat::Sarif,
    ),
    (
        crate::document::terraform::looks_like_prefix,
        SourceFormat::TerraformPlan,
    ),
    (
        crate::document::cyclonedx::looks_like_json_prefix,
        SourceFormat::CycloneDx,
    ),
    (crate::document::spdx::looks_like_prefix, SourceFormat::Spdx),
    (
        crate::document::stix::looks_like_prefix,
        SourceFormat::StixJson,
    ),
    (
        crate::document::taxii::looks_like_prefix,
        SourceFormat::TaxiiJson,
    ),
    (
        crate::document::jsonpatch::looks_like_prefix,
        SourceFormat::JsonPatch,
    ),
    (
        crate::document::jsonfeed::looks_like_prefix,
        SourceFormat::JsonFeed,
    ),
    (crate::document::iiif::looks_like_prefix, SourceFormat::Iiif),
    (
        crate::document::csl_json::looks_like_prefix,
        SourceFormat::CslJson,
    ),
    (
        crate::document::cloudevents::looks_like_prefix,
        SourceFormat::CloudEvents,
    ),
    (
        crate::document::fhir::looks_like_prefix,
        SourceFormat::FhirJson,
    ),
    (crate::document::avro::looks_like_prefix, SourceFormat::Avro),
    (
        crate::document::otlp::looks_like_prefix,
        SourceFormat::OtlpJson,
    ),
    (
        crate::document::ocel::looks_like_prefix,
        SourceFormat::OcelJson,
    ),
    (
        crate::document::jsonapi::looks_like_prefix,
        SourceFormat::JsonApi,
    ),
    (
        crate::document::openlabel::looks_like_prefix,
        SourceFormat::OpenLabel,
    ),
    (
        crate::document::cityjson::looks_like_prefix,
        SourceFormat::CityJson,
    ),
    (crate::document::har::looks_like_prefix, SourceFormat::Har),
    (
        crate::document::openapi::looks_like_json_prefix,
        SourceFormat::Openapi,
    ),
    (
        crate::document::asyncapi::looks_like_json_prefix,
        SourceFormat::Asyncapi,
    ),
    (
        crate::document::jsonschema::looks_like_json_prefix,
        SourceFormat::JsonSchema,
    ),
    (
        crate::geospatial::topojson::looks_like_topojson_prefix,
        SourceFormat::TopoJson,
    ),
    (
        crate::geospatial::geojson_seq::looks_like_rfc8142_prefix,
        SourceFormat::GeoJsonSeq,
    ),
    (
        crate::document::json_seq::looks_like_prefix,
        SourceFormat::JsonSeq,
    ),
    (
        crate::document::jsonld::looks_like_prefix,
        SourceFormat::JsonLd,
    ),
    (looks_like_geojson, SourceFormat::GeoJson),
];

/// Plain JSON that is drawn as a diagram, in the order tried, once no JSON
/// vocabulary matched: a `.json` file after [`JSON_FILE_SNIFFERS`], and a
/// file without an extension once it starts like JSON.
#[cfg(not(target_arch = "wasm32"))]
const JSON_DIAGRAM_SNIFFERS: &[PrefixSniffer] = &[
    (looks_like_chart_json, SourceFormat::Chart),
    (looks_like_excalidraw_json, SourceFormat::Excalidraw),
];

/// The vocabularies a `.yaml` or `.yml` file is checked for, in this order;
/// a file that matches none is plain YAML.
///
/// It names the same vocabularies as [`YAML_DOCUMENT_SNIFFERS`], in the same
/// order.
#[cfg(not(target_arch = "wasm32"))]
const YAML_FILE_SNIFFERS: &[PrefixSniffer] = &[
    (
        crate::document::kubernetes::looks_like_yaml_prefix,
        SourceFormat::Kubernetes,
    ),
    (
        crate::document::compose::looks_like_yaml_prefix,
        SourceFormat::Compose,
    ),
    (
        crate::document::github_actions::looks_like_yaml_prefix,
        SourceFormat::GithubActions,
    ),
    (
        crate::document::openapi::looks_like_yaml_prefix,
        SourceFormat::Openapi,
    ),
    (
        crate::document::asyncapi::looks_like_yaml_prefix,
        SourceFormat::Asyncapi,
    ),
    (
        crate::document::jsonschema::looks_like_yaml_prefix,
        SourceFormat::JsonSchema,
    ),
];

/// Science and engineering files, in the order they are tried: building
/// energy models, GNSS observations, simulation input and fields, medical
/// and astronomy images, genome and sequence alignments, bibliographies,
/// circuit netlists, chemistry files, old spreadsheet interchange formats,
/// SQLite databases and Encapsulated PostScript.
#[cfg(not(target_arch = "wasm32"))]
const SCIENCE_FILE_SNIFFERS: &[ContentSniffer] = &[
    (
        Sniff::Prefix(crate::document::energyplus::looks_like_idf_prefix),
        SourceFormat::EnergyPlusIdf,
    ),
    (
        Sniff::Prefix(crate::document::energyplus::looks_like_epw_prefix),
        SourceFormat::EnergyPlusEpw,
    ),
    (
        Sniff::Prefix(crate::document::rinex::looks_like_prefix),
        SourceFormat::Rinex,
    ),
    (
        Sniff::Prefix(crate::cad::sat::looks_like_prefix),
        SourceFormat::Sat,
    ),
    (
        Sniff::Prefix(crate::document::fds::looks_like_prefix),
        SourceFormat::Fds,
    ),
    (
        Sniff::Prefix(crate::document::plist::looks_like_prefix),
        SourceFormat::Plist,
    ),
    (
        Sniff::Prefix(crate::document::premis::looks_like_prefix),
        SourceFormat::Premis,
    ),
    (
        Sniff::Prefix(crate::cad::openfoam_field::looks_like_prefix),
        SourceFormat::OpenFoamField,
    ),
    (
        Sniff::Prefix(crate::document::nifti::looks_like_prefix),
        SourceFormat::Nifti,
    ),
    (
        Sniff::Prefix(crate::document::fits::looks_like_prefix),
        SourceFormat::Fits,
    ),
    (
        Sniff::Prefix(crate::document::gff::looks_like_gff3_prefix),
        SourceFormat::Gff3,
    ),
    (
        Sniff::Prefix(crate::document::gff::looks_like_gtf_prefix),
        SourceFormat::Gtf,
    ),
    (
        Sniff::Prefix(crate::document::sam::looks_like_prefix),
        SourceFormat::Sam,
    ),
    (
        Sniff::Prefix(crate::document::maf::looks_like_prefix),
        SourceFormat::Maf,
    ),
    (
        Sniff::Prefix(crate::document::newick::looks_like_prefix),
        SourceFormat::Newick,
    ),
    (
        Sniff::Prefix(crate::document::stockholm::looks_like_prefix),
        SourceFormat::Stockholm,
    ),
    (
        Sniff::Prefix(crate::document::clustal::looks_like_prefix),
        SourceFormat::Clustal,
    ),
    (
        Sniff::Prefix(crate::document::nexus::looks_like_prefix),
        SourceFormat::Nexus,
    ),
    (
        Sniff::Prefix(crate::document::genbank::looks_like_prefix),
        SourceFormat::Genbank,
    ),
    (
        Sniff::Prefix(crate::document::uniprot::looks_like_prefix),
        SourceFormat::Uniprot,
    ),
    (
        Sniff::Prefix(crate::document::ris::looks_like_prefix),
        SourceFormat::Ris,
    ),
    (
        Sniff::Prefix(crate::cad::spice::looks_like_prefix),
        SourceFormat::Spice,
    ),
    (
        Sniff::Prefix(crate::document::embl::looks_like_prefix),
        SourceFormat::Embl,
    ),
    (
        Sniff::Prefix(crate::document::mrc::looks_like_prefix),
        SourceFormat::Mrc,
    ),
    (
        Sniff::Prefix(crate::document::netcdf::looks_like_prefix),
        SourceFormat::Netcdf,
    ),
    (
        Sniff::Prefix(looks_like_geopackage_prefix),
        SourceFormat::Geopackage,
    ),
    (
        Sniff::Prefix(looks_like_sqlite_prefix),
        SourceFormat::Sqlite,
    ),
    (
        Sniff::Prefix(crate::document::sylk::looks_like_prefix),
        SourceFormat::Sylk,
    ),
    (
        Sniff::Prefix(crate::document::dif::looks_like_prefix),
        SourceFormat::Dif,
    ),
    (
        Sniff::Prefix(crate::document::fastx::looks_like_fastq_prefix),
        SourceFormat::Fastq,
    ),
    (
        Sniff::Prefix(crate::document::fastx::looks_like_fasta_prefix),
        SourceFormat::Fasta,
    ),
    (
        Sniff::Prefix(crate::document::vcf::looks_like_prefix),
        SourceFormat::Vcf,
    ),
    (
        Sniff::Prefix(crate::document::wig::looks_like_prefix),
        SourceFormat::Wig,
    ),
    (
        Sniff::Prefix(crate::document::cif::looks_like_prefix),
        SourceFormat::Cif,
    ),
    (
        Sniff::Prefix(crate::document::cml::looks_like_prefix),
        SourceFormat::Cml,
    ),
    (
        Sniff::Prefix(crate::document::mol2::looks_like_prefix),
        SourceFormat::Mol2,
    ),
    (
        Sniff::Prefix(crate::document::turtle::looks_like_prefix),
        SourceFormat::Turtle,
    ),
    (
        Sniff::Prefix(crate::document::eps::looks_like_prefix),
        SourceFormat::Eps,
    ),
    (
        Sniff::Prefix(crate::document::molfile::looks_like_rxn_prefix),
        SourceFormat::Rxn,
    ),
];

/// Geographic XML (KML, GPX, GML, GeoRSS), GML graphs, RDF/XML, web feeds
/// and Well-Known Text, in the order they are tried.
#[cfg(not(target_arch = "wasm32"))]
const GEO_AND_FEED_SNIFFERS: &[ContentSniffer] = &[
    (
        Sniff::Prefix(crate::geospatial::kml::looks_like_kml_prefix),
        SourceFormat::Kml,
    ),
    (
        Sniff::Prefix(crate::geospatial::gpx::looks_like_gpx_prefix),
        SourceFormat::Gpx,
    ),
    (
        Sniff::Prefix(crate::geospatial::gml::looks_like_gml_prefix),
        SourceFormat::Gml,
    ),
    (
        Sniff::Prefix(crate::document::gml_graph::looks_like_prefix),
        SourceFormat::GraphGml,
    ),
    (
        Sniff::Prefix(crate::geospatial::georss::looks_like_georss_prefix),
        SourceFormat::GeoRss,
    ),
    (
        Sniff::Prefix(crate::document::rdfxml::looks_like_prefix),
        SourceFormat::RdfXml,
    ),
    (
        Sniff::Prefix(crate::document::feed::looks_like_prefix),
        SourceFormat::Feed,
    ),
    (
        Sniff::Prefix(crate::geospatial::wkt::looks_like_wkt_prefix),
        SourceFormat::Wkt,
    ),
];

/// Contact cards, e-books, scholarly and archival XML (JATS, TEI, EAD,
/// METS, MODS, MARC), metadata, business reports (UBL, XBRL), technical
/// publications (S1000D, DocBook, DITA) and Palm and Mobipocket books, in
/// the order they are tried.
#[cfg(not(target_arch = "wasm32"))]
const PUBLISHING_SNIFFERS: &[ContentSniffer] = &[
    (
        Sniff::Prefix(crate::document::vcard::looks_like_vcard_prefix),
        SourceFormat::Vcard,
    ),
    (
        Sniff::Prefix(crate::document::fb2::looks_like_prefix),
        SourceFormat::Fb2,
    ),
    (
        Sniff::Prefix(crate::document::jats::looks_like_prefix),
        SourceFormat::Jats,
    ),
    (
        Sniff::Prefix(crate::document::tei::looks_like_prefix),
        SourceFormat::Tei,
    ),
    (
        Sniff::Prefix(crate::document::ead::looks_like_prefix),
        SourceFormat::Ead,
    ),
    (
        Sniff::Prefix(crate::document::eac_cpf::looks_like_prefix),
        SourceFormat::EacCpf,
    ),
    (
        Sniff::Prefix(crate::document::dc::looks_like_prefix),
        SourceFormat::DublinCore,
    ),
    (
        Sniff::Prefix(crate::document::iso19115::looks_like_prefix),
        SourceFormat::Iso19115,
    ),
    (
        Sniff::Prefix(crate::document::ubl::looks_like_prefix),
        SourceFormat::Ubl,
    ),
    (
        Sniff::Prefix(crate::document::xbrl::looks_like_prefix),
        SourceFormat::Xbrl,
    ),
    (
        Sniff::Prefix(crate::document::s1000d::looks_like_prefix),
        SourceFormat::S1000d,
    ),
    (
        Sniff::Prefix(crate::document::alto::looks_like_prefix),
        SourceFormat::Alto,
    ),
    (
        Sniff::Prefix(crate::document::mets::looks_like_prefix),
        SourceFormat::Mets,
    ),
    (
        Sniff::Prefix(crate::document::marcxml::looks_like_prefix),
        SourceFormat::Marcxml,
    ),
    (
        Sniff::Prefix(crate::document::marc::looks_like_prefix),
        SourceFormat::Marc,
    ),
    (
        Sniff::Prefix(crate::document::mods::looks_like_prefix),
        SourceFormat::Mods,
    ),
    (
        Sniff::Prefix(crate::document::docbook::looks_like_prefix),
        SourceFormat::Docbook,
    ),
    (
        Sniff::Prefix(crate::document::dita::looks_like_prefix),
        SourceFormat::Dita,
    ),
    (
        Sniff::Prefix(crate::document::pdb::looks_like_prefix),
        SourceFormat::Pdb,
    ),
    (
        Sniff::Prefix(crate::document::mobi::looks_like_prefix),
        SourceFormat::Mobi,
    ),
];

/// JSON vocabularies tried after the text formats: patches, feeds, IIIF,
/// citations, events, FHIR, Avro schemas, telemetry, event logs, JSON:API,
/// labels and CityJSON, in this order.
#[cfg(not(target_arch = "wasm32"))]
const JSON_RECORD_SNIFFERS: &[ContentSniffer] = &[
    (
        Sniff::Prefix(crate::document::jsonpatch::looks_like_prefix),
        SourceFormat::JsonPatch,
    ),
    (
        Sniff::Prefix(crate::document::jsonfeed::looks_like_prefix),
        SourceFormat::JsonFeed,
    ),
    (
        Sniff::Prefix(crate::document::iiif::looks_like_prefix),
        SourceFormat::Iiif,
    ),
    (
        Sniff::Prefix(crate::document::csl_json::looks_like_prefix),
        SourceFormat::CslJson,
    ),
    (
        Sniff::Prefix(crate::document::cloudevents::looks_like_prefix),
        SourceFormat::CloudEvents,
    ),
    (
        Sniff::Prefix(crate::document::fhir::looks_like_prefix),
        SourceFormat::FhirJson,
    ),
    (
        Sniff::Prefix(crate::document::avro::looks_like_prefix),
        SourceFormat::Avro,
    ),
    (
        Sniff::Prefix(crate::document::otlp::looks_like_prefix),
        SourceFormat::OtlpJson,
    ),
    (
        Sniff::Prefix(crate::document::ocel::looks_like_prefix),
        SourceFormat::OcelJson,
    ),
    (
        Sniff::Prefix(crate::document::jsonapi::looks_like_prefix),
        SourceFormat::JsonApi,
    ),
    (
        Sniff::Prefix(crate::document::openlabel::looks_like_prefix),
        SourceFormat::OpenLabel,
    ),
    (
        Sniff::Prefix(crate::document::cityjson::looks_like_prefix),
        SourceFormat::CityJson,
    ),
];

/// A WARC file, plain or gzip-compressed record by record.
#[cfg(not(target_arch = "wasm32"))]
fn looks_like_warc(prefix: &[u8], path: &Path) -> bool {
    crate::document::warc::looks_like_prefix(prefix)
        || (prefix.starts_with(b"\x1f\x8b") && crate::document::warc::looks_like_gzip_file(path))
}

/// The format of the first check in `sniffers` that matches.
#[cfg(not(target_arch = "wasm32"))]
fn sniff_content(sniffers: &[ContentSniffer], prefix: &[u8], path: &Path) -> Option<SourceFormat> {
    sniffers
        .iter()
        .find(|(sniff, _)| match *sniff {
            Sniff::Prefix(matches) => matches(prefix),
            Sniff::PrefixAndFile(matches) => matches(prefix, path),
        })
        .map(|&(_, format)| format)
}

fn read_format_prefix(path: &Path) -> Result<Vec<u8>> {
    use std::io::Read;

    let mut file = std::fs::File::open(path)?;
    let mut bytes = Vec::with_capacity(FORMAT_SNIFF_BYTES as usize);
    std::io::Read::take(&mut file, FORMAT_SNIFF_BYTES).read_to_end(&mut bytes)?;
    Ok(bytes)
}

/// Maps the `mimetype` entry of an OpenDocument or StarOffice package to the
/// matching document format, so a package without its extension is not taken
/// for another ZIP-based format that also stores a `content.xml`.
fn odf_package_format(path: &Path) -> Option<SourceFormat> {
    const MIMETYPE_LIMIT: u64 = 256;
    let mut package =
        crate::ooxml::ZipPackage::sniff(path, crate::ooxml::ZipLimits::per_entry(MIMETYPE_LIMIT))?;
    let bytes = package.read_limited("mimetype", MIMETYPE_LIMIT).ok()?;
    let mimetype = std::str::from_utf8(&bytes).ok()?.trim();
    let kind = mimetype
        .strip_prefix("application/vnd.oasis.opendocument.")
        .or_else(|| mimetype.strip_prefix("application/vnd.sun.xml."))?;
    let kind = kind.strip_suffix("-template").unwrap_or(kind);
    match kind {
        "text" | "writer" | "writer.global" => Some(SourceFormat::Odt),
        "spreadsheet" | "calc" => Some(SourceFormat::Ods),
        "presentation" | "impress" => Some(SourceFormat::Odp),
        "graphics" | "draw" => Some(SourceFormat::Odg),
        _ => None,
    }
}

fn looks_like_legacy_visio_xml(text: &str) -> bool {
    let mut remaining = text.trim_start();
    loop {
        if let Some(after_declaration) = remaining.strip_prefix("<?") {
            let Some((_, tail)) = after_declaration.split_once("?>") else {
                return false;
            };
            remaining = tail.trim_start();
            continue;
        }
        if let Some(after_comment) = remaining.strip_prefix("<!--") {
            let Some((_, tail)) = after_comment.split_once("-->") else {
                return false;
            };
            remaining = tail.trim_start();
            continue;
        }
        break;
    }
    let Some(tag) = remaining.strip_prefix('<') else {
        return false;
    };
    let name = tag
        .split(|character: char| {
            character.is_ascii_whitespace() || character == '/' || character == '>'
        })
        .next()
        .unwrap_or_default();
    name.rsplit(':').next() == Some("VisioDocument")
}

fn looks_like_eml(bytes: &[u8]) -> bool {
    let mut has_from = false;
    let mut has_subject_or_date = false;
    let mut saw_header_body_separator = false;
    for raw_line in bytes.split(|byte| *byte == b'\n').take(64) {
        let line = raw_line.strip_suffix(b"\r").unwrap_or(raw_line);
        if line.is_empty() {
            saw_header_body_separator = true;
            break;
        }
        if line.first().is_some_and(u8::is_ascii_whitespace) {
            continue;
        }
        let Some(colon) = line.iter().position(|byte| *byte == b':') else {
            return false;
        };
        let name = &line[..colon];
        has_from |= name.eq_ignore_ascii_case(b"From");
        has_subject_or_date |=
            name.eq_ignore_ascii_case(b"Subject") || name.eq_ignore_ascii_case(b"Date");
    }
    saw_header_body_separator && has_from && has_subject_or_date
}

fn looks_like_mhtml(bytes: &[u8]) -> bool {
    let prefix = String::from_utf8_lossy(bytes).to_ascii_lowercase();
    let header = prefix.split("\r\n\r\n").next().unwrap_or(&prefix);
    header.contains("multipart/related") && header.contains("text/html")
}

fn looks_like_ical(bytes: &[u8]) -> bool {
    let text = String::from_utf8_lossy(bytes)
        .trim_start_matches('\u{feff}')
        .to_ascii_uppercase();
    text.contains("BEGIN:VCALENDAR")
        && (text.contains("BEGIN:VEVENT")
            || text.contains("BEGIN:VTODO")
            || text.contains("BEGIN:VJOURNAL")
            || text.contains("BEGIN:VFREEBUSY"))
}

fn looks_like_vcalendar(bytes: &[u8]) -> bool {
    let text = String::from_utf8_lossy(bytes).to_ascii_uppercase();
    text.contains("BEGIN:VCALENDAR")
        && text.contains("VERSION:1.0")
        && (text.contains("BEGIN:VEVENT") || text.contains("BEGIN:VTODO"))
}

fn looks_like_nastran_bdf(bytes: &[u8]) -> bool {
    bytes.split(|byte| *byte == b'\n').any(|raw_line| {
        let line = String::from_utf8_lossy(raw_line);
        let line = line.trim_end_matches('\r');
        if line.trim().is_empty() || line.trim_start().starts_with('$') {
            return false;
        }
        let first = if line.contains(',') {
            line.split(',').next().unwrap_or_default().trim()
        } else {
            let first_fixed = line.get(..8).unwrap_or_default().trim();
            if first_fixed.split_whitespace().count() > 1 {
                line.split_whitespace().next().unwrap_or_default()
            } else {
                first_fixed
            }
        };
        first.eq_ignore_ascii_case("GRID") || first.eq_ignore_ascii_case("GRID*")
    })
}

fn looks_like_lsdyna_keyword(bytes: &[u8]) -> bool {
    let mut has_keyword = false;
    let mut has_nodes = false;
    let mut has_elements = false;
    for raw_line in bytes.split(|byte| *byte == b'\n') {
        let line = String::from_utf8_lossy(raw_line);
        let line = line.trim().trim_start_matches('\u{feff}').trim();
        if line.is_empty() || line.starts_with('$') {
            continue;
        }
        let upper = line.to_ascii_uppercase();
        has_keyword |= upper == "*KEYWORD" || upper.starts_with("*KEYWORD ");
        has_nodes |= upper == "*NODE" || upper.starts_with("*NODE ") || upper.starts_with("*NODE,");
        has_elements |= upper.starts_with("*ELEMENT_");
    }
    has_keyword || (has_nodes && has_elements)
}

fn looks_like_jupyter_notebook(bytes: &[u8]) -> bool {
    let text = String::from_utf8_lossy(bytes);
    let text = text.trim_start_matches('\u{feff}').trim_start();
    text.starts_with('{')
        && text.contains("\"nbformat\"")
        && text.contains("\"cells\"")
        && text.contains("\"cell_type\"")
}

fn looks_like_medit_mesh(bytes: &[u8]) -> bool {
    for raw_line in bytes.split(|byte| *byte == b'\n') {
        let line = String::from_utf8_lossy(raw_line);
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        return line
            .split_whitespace()
            .next()
            .is_some_and(|keyword| keyword.eq_ignore_ascii_case("MeshVersionFormatted"));
    }
    false
}

fn looks_like_medit_binary(bytes: &[u8]) -> bool {
    if bytes.len() < 20 {
        return false;
    }
    let order = match bytes.get(..4) {
        Some([1, 0, 0, 0]) => true,
        Some([0, 0, 0, 1]) => false,
        _ => return false,
    };
    let read_i32 = |offset: usize| -> Option<i32> {
        let raw: [u8; 4] = bytes.get(offset..offset.checked_add(4)?)?.try_into().ok()?;
        Some(if order {
            i32::from_le_bytes(raw)
        } else {
            i32::from_be_bytes(raw)
        })
    };
    let Some(version) = read_i32(4) else {
        return false;
    };
    if !(1..=4).contains(&version) || read_i32(8) != Some(3) {
        return false;
    }
    let dimension_offset = if version >= 3 { 20 } else { 16 };
    read_i32(dimension_offset).is_some_and(|dimension| matches!(dimension, 2 | 3))
}

fn looks_like_off_mesh(bytes: &[u8]) -> bool {
    for raw_line in bytes.split(|byte| *byte == b'\n') {
        let line = String::from_utf8_lossy(raw_line);
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let header = line.split_whitespace().next().unwrap_or_default();
        return ["OFF", "COFF", "NOFF", "CNOFF"]
            .iter()
            .any(|supported| header.eq_ignore_ascii_case(supported));
    }
    false
}

fn looks_like_abaqus_inp(bytes: &[u8]) -> bool {
    let text = String::from_utf8_lossy(bytes);
    let mut has_heading = false;
    let mut has_nodes = false;
    let mut has_elements = false;
    for line in text
        .lines()
        .map(str::trim)
        .map(|line| line.trim_start_matches('\u{feff}').trim())
    {
        if line.starts_with("**") || !line.starts_with('*') {
            continue;
        }
        let keyword = line
            .split(',')
            .next()
            .unwrap_or_default()
            .trim()
            .to_ascii_uppercase();
        match keyword.as_str() {
            "*HEADING" => has_heading = true,
            "*NODE" => has_nodes = true,
            "*ELEMENT" => has_elements = true,
            _ => {}
        }
    }
    has_nodes && (has_heading || has_elements)
}

impl std::fmt::Display for SourceFormat {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Every format is named by its descriptor (`FORMAT_FAMILIES`); a
        // test checks that none is missing.
        formatter.write_str(format_spec(*self).map_or("", |spec| spec.name))
    }
}

#[derive(Clone, Debug)]
pub struct ConvertOptions {
    pub max_input_bytes: u64,
    /// Maximum expanded PDF stream or ZIP entry/image bytes.
    pub max_zip_entry_bytes: u64,
    pub max_pages: usize,
    pub max_xml_events: usize,
    pub include_metadata: bool,
    pub precision: usize,
    pub jobs: usize,
    /// Render the fonts embedded in PDF and Word files as exact glyph outlines
    /// instead of editable substitute-font text. This improves fidelity but requires the caller to
    /// verify the source font's outline/embedding rights.
    pub outline_embedded_pdf_text: bool,
    /// The password of an encrypted PDF: the one that opens it or the one of
    /// its owner. A PDF that opens without a password needs none here.
    pub password: Option<String>,
    /// draw.io shape libraries to draw `shape=mxgraph.<library>.<name>` with.
    ///
    /// Each entry is a stencil XML file or a directory of them, as shipped in
    /// draw.io's own `stencils` folder. Without one, a shape from a library is
    /// drawn as a labelled placeholder, because the outline lives in the
    /// library rather than in the diagram. A shape the diagram carries inline,
    /// as `shape=stencil(...)`, is always drawn.
    pub stencil_paths: Vec<std::path::PathBuf>,
    /// Keep a copy of a draw.io page's own source in the SVG it produces, in
    /// the `content` attribute draw.io itself uses.
    ///
    /// The SVG stays a picture for every renderer, and both draw.io and
    /// [`crate::svg_to_document`] can restore the editable diagram from it.
    /// Off by default: it roughly doubles the output and puts the source
    /// document inside a file that is usually shared as an image.
    pub embed_drawio_source: bool,
    /// Fills a traced raster image (PNG, JPEG, BMP, GIF, WebP, TIFF, Netpbm)
    /// is reduced to, black ink included.
    ///
    /// `1` is a plain black-and-white trace. Larger values reproduce shading
    /// more closely, as stacked flat-gray layers, at a larger output size;
    /// values above 16 are treated as 16. Default 8.
    pub raster_tones: u8,
    /// How closely a traced raster image follows its source: see
    /// [`crate::vectorize::RasterFidelity`]. Default standard.
    pub raster_fidelity: crate::vectorize::RasterFidelity,
    /// Write each page gzip-compressed, as `page-NNNN.svgz` instead of
    /// `page-NNNN.svg`.
    ///
    /// The content is the same SVG, about a third of the size for path-heavy
    /// pages; [`crate::svgz::decompress`] gives it back. Only
    /// [`convert_path`] writes files, so [`convert_bytes`] ignores this. Off
    /// by default, because not every viewer opens SVGZ.
    pub svgz: bool,
}

impl Default for ConvertOptions {
    fn default() -> Self {
        Self {
            max_input_bytes: 512 * 1024 * 1024,
            max_zip_entry_bytes: 128 * 1024 * 1024,
            max_pages: 10_000,
            max_xml_events: 5_000_000,
            include_metadata: true,
            precision: 5,
            jobs: 1,
            outline_embedded_pdf_text: false,
            password: None,
            stencil_paths: Vec::new(),
            embed_drawio_source: false,
            raster_tones: 8,
            raster_fidelity: crate::vectorize::RasterFidelity::Standard,
            svgz: false,
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct PageReport {
    pub number: usize,
    pub svg: String,
    pub width_points: f64,
    pub height_points: f64,
    pub node_count: usize,
    pub warning_count: usize,
    pub warnings: Vec<String>,
    pub estimated_ir_bytes: usize,
    /// What the reader recorded about the source page, when it records
    /// anything: an SXF sheet's paper size, views, layers, texts and the
    /// items it did not draw.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_report: Option<serde_json::Value>,
}

#[derive(Clone, Debug, Serialize)]
pub struct ConversionReport {
    pub converter: &'static str,
    pub version: &'static str,
    pub source: String,
    pub source_format: SourceFormat,
    pub output_directory: String,
    pub elapsed_ms: u128,
    pub input_bytes: u64,
    pub page_count: usize,
    pub largest_page_ir_bytes: usize,
    pub pages: Vec<PageReport>,
    pub warnings: Vec<String>,
}

#[cfg(not(target_arch = "wasm32"))]
pub fn convert_path(
    input: impl AsRef<Path>,
    output_directory: impl AsRef<Path>,
    options: &ConvertOptions,
) -> Result<ConversionReport> {
    let output_directory = output_directory.as_ref();
    publish_conversion(output_directory, |staging| {
        convert_path_into(input.as_ref(), staging, output_directory, options)
    })
}

/// Runs `convert` on a private staging directory and, when it succeeds,
/// publishes what it wrote as `output_directory`, which must be empty or
/// not exist yet. A failed conversion leaves nothing behind.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn publish_conversion<T>(
    output_directory: &Path,
    convert: impl FnOnce(&Path) -> Result<T>,
) -> Result<T> {
    let output_existed = match fs::symlink_metadata(output_directory) {
        Ok(metadata) => {
            if !metadata.is_dir() || fs::read_dir(output_directory)?.next().is_some() {
                return Err(Error::InvalidInput("output directory must be empty".into()));
            }
            true
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
        Err(error) => return Err(error.into()),
    };
    let parent = output_directory
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    fs::create_dir_all(parent)?;
    let staging = tempfile::Builder::new()
        .prefix(".docsvg-")
        .tempdir_in(if output_existed {
            output_directory
        } else {
            parent
        })?;
    let new_directory_permissions = if !output_existed {
        // TempDir is private by default. Match the permissions that ordinary
        // create_dir_all would have given a new output directory instead.
        let probe = staging.path().join(".directory-permissions");
        fs::create_dir(&probe)?;
        let permissions = fs::metadata(&probe)?.permissions();
        fs::remove_dir(&probe)?;
        Some(permissions)
    } else {
        None
    };
    let report = convert(staging.path())?;
    if output_existed {
        publish_into_existing_directory(staging.path(), output_directory)?;
        return Ok(report);
    }
    fs::set_permissions(staging.path(), new_directory_permissions.unwrap())?;
    fs::rename(staging.path(), output_directory)?;
    Ok(report)
}

#[cfg(not(target_arch = "wasm32"))]
fn publish_into_existing_directory(staging: &Path, output_directory: &Path) -> Result<()> {
    let mut entries = fs::read_dir(staging)?.collect::<std::io::Result<Vec<_>>>()?;
    // conversion.json is the completion marker. Publish it after every page.
    entries.sort_by_key(|entry| {
        let name = entry.file_name();
        (name == "conversion.json", name)
    });
    let mut published = Vec::with_capacity(entries.len());
    for entry in entries {
        let destination = output_directory.join(entry.file_name());
        if let Err(error) = publish_staged_file(&entry.path(), &destination) {
            for path in published {
                let _ = fs::remove_file(path);
            }
            return Err(error);
        }
        published.push(destination);
    }
    Ok(())
}

#[cfg(not(target_arch = "wasm32"))]
fn publish_staged_file(source: &Path, destination: &Path) -> Result<()> {
    match fs::hard_link(source, destination) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => Err(error.into()),
        Err(_) => copy_staged_file(source, destination), // Some filesystems do not support hard links.
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn copy_staged_file(source: &Path, destination: &Path) -> Result<()> {
    let mut input = fs::File::open(source)?;
    let mut output = create_private_new_file(destination)?;
    let copied = (|| -> std::io::Result<()> {
        std::io::copy(&mut input, &mut output)?;
        output.flush()?;
        output.set_permissions(input.metadata()?.permissions())?;
        Ok(())
    })();
    if let Err(error) = copied {
        drop(output);
        let _ = fs::remove_file(destination);
        return Err(error.into());
    }
    Ok(())
}

#[cfg(not(target_arch = "wasm32"))]
fn create_private_new_file(path: &Path) -> std::io::Result<fs::File> {
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.open(path)
}

/// Detects `input`'s format and hands every page it draws to `sink`. The
/// format, the input size and the document warnings are returned; what the
/// pages become is up to the sink.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn convert_path_with(
    input: &Path,
    options: &ConvertOptions,
    sink: &mut dyn PageConsumer,
) -> Result<(SourceFormat, u64, Vec<String>)> {
    let input_bytes = checked_input_bytes(input, options)?;
    let format = SourceFormat::detect(input)?;
    // Every format is converted through its descriptor (`FORMAT_FAMILIES`).
    let warnings = convert_with_spec(format, input, options, sink)?;
    Ok((format, input_bytes, warnings))
}

/// The checks [`convert_path_with`] makes before it detects the format:
/// `input` is a regular file within `max_input_bytes`. Returns its size.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn checked_input_bytes(input: &Path, options: &ConvertOptions) -> Result<u64> {
    let metadata = fs::metadata(input)?;
    if !metadata.is_file() {
        return Err(Error::InvalidInput(format!(
            "{} is not a regular file",
            input.display()
        )));
    }
    if metadata.len() > options.max_input_bytes {
        return Err(Error::LimitExceeded(format!(
            "input is {} bytes; maximum is {} bytes",
            metadata.len(),
            options.max_input_bytes
        )));
    }
    if options.jobs == 0 {
        return Err(Error::InvalidInput("jobs must be at least 1".into()));
    }
    Ok(metadata.len())
}

/// Converts `input`, already known to be `format`, with the built-in reader.
#[cfg(all(feature = "format-plugins", not(target_arch = "wasm32")))]
pub(crate) fn convert_built_in(
    format: SourceFormat,
    input: &Path,
    options: &ConvertOptions,
    sink: &mut dyn PageConsumer,
) -> Result<Vec<String>> {
    convert_with_spec(format, input, options, sink)
}

/// Writes `report` as the `conversion.json` of `output_directory`.
#[cfg(all(feature = "format-plugins", not(target_arch = "wasm32")))]
pub(crate) fn write_conversion_manifest(
    output_directory: &Path,
    report: &impl Serialize,
) -> Result<()> {
    let mut manifest = create_private_new_file(&output_directory.join("conversion.json"))?;
    let mut writer = BufWriter::new(&mut manifest);
    serde_json::to_writer_pretty(&mut writer, report)?;
    writer.write_all(b"\n")?;
    writer.flush()?;
    Ok(())
}

/// The most threads that write page files at once.
#[cfg(not(target_arch = "wasm32"))]
const MAX_PAGE_WRITERS: usize = 8;

#[cfg(not(target_arch = "wasm32"))]
fn page_writer_count() -> usize {
    std::thread::available_parallelism()
        .map_or(1, std::num::NonZeroUsize::get)
        .clamp(1, MAX_PAGE_WRITERS)
}

/// [`convert_path_with`] into a [`PageSink`] whose pages are written on
/// their own threads.
///
/// Writing a page's SVG (shortening path data, counting the page) was most
/// of the time on large PDF and spreadsheet pages, three quarters of it on
/// PDFs whose text is drawn as outlines, so the reader goes on to the next
/// page while several writers each write one page to its own file. A few
/// finished pages at most wait between them. Pages are written to the same
/// files with the same reports, listed in the order the reader gave them.
///
/// The first error stops the reader. Writers finish the pages already handed
/// to them, so the error reported is the one on the earliest page, as when
/// pages were written one after another; an error writing a page wins over
/// the reader's, since the reader only learns that the writing stopped.
#[cfg(not(target_arch = "wasm32"))]
fn convert_path_with_page_writer(
    input: &Path,
    output_directory: &Path,
    options: &ConvertOptions,
) -> Result<(SourceFormat, u64, Vec<String>, Vec<PageReport>)> {
    convert_path_with_page_writers(input, output_directory, options, 1, page_writer_count())
}

#[cfg(not(target_arch = "wasm32"))]
fn convert_path_with_page_writers(
    input: &Path,
    output_directory: &Path,
    options: &ConvertOptions,
    first_writers: usize,
    max_writers: usize,
) -> Result<(SourceFormat, u64, Vec<String>, Vec<PageReport>)> {
    use std::sync::atomic::AtomicBool;
    use std::sync::{Mutex, mpsc};

    let sink = PageSink::new(output_directory, options);
    let stopped = AtomicBool::new(false);
    let (page_sender, page_receiver) = mpsc::sync_channel::<(usize, Page)>(1);
    let page_receiver = Mutex::new(page_receiver);
    let (report_sender, report_receiver) = mpsc::channel::<(usize, Result<PageReport>)>();
    std::thread::scope(|scope| {
        let mut writers = PageWriters {
            scope,
            sink: &sink,
            stopped: &stopped,
            pages: &page_receiver,
            reports: report_sender,
            handles: Vec::new(),
            max: max_writers.max(1),
        };
        for _ in 0..first_writers.clamp(1, writers.max) {
            writers.spawn();
        }
        let mut dispatch = DispatchingSink {
            sender: Some(page_sender),
            writers,
            busy_pages: 0,
            sent: 0,
            max_pages: options.max_pages,
            over_limit: false,
        };
        let converted = convert_path_with(input, options, &mut dispatch);
        let DispatchingSink {
            sender,
            writers,
            sent,
            over_limit,
            ..
        } = dispatch;
        // Closing the channel tells the writers that no more pages come.
        drop(sender);
        writers.join();
        let mut written: Vec<Option<Result<PageReport>>> = (0..sent).map(|_| None).collect();
        for (sequence, report) in report_receiver {
            written[sequence] = Some(report);
        }
        let mut reports = Vec::with_capacity(sent);
        for report in written {
            match report {
                Some(Ok(report)) => reports.push(report),
                Some(Err(error)) => return Err(error),
                None => return Err(Error::InvalidInput("a page writer stopped".into())),
            }
        }
        if over_limit {
            return Err(page_limit_error(options.max_pages));
        }
        let (format, input_bytes, warnings) = converted?;
        let finished = PageSink { reports, ..sink };
        Ok((format, input_bytes, warnings, finished.finish()?))
    })
}

/// The threads of [`convert_path_with_page_writer`] that write pages. One
/// starts with the conversion and another joins, up to `max`, only after
/// the reader has found every writer busy [`BUSY_PAGES_BEFORE_A_WRITER`]
/// pages in a row. Each writer keeps more pages in memory and frees on
/// another thread what the reader allocated, which made a large spreadsheet
/// whose reader nearly kept up with one writer a tenth slower with two and
/// a fifth with four; its reader found the writer busy three pages in a row
/// once, never eight.
#[cfg(not(target_arch = "wasm32"))]
struct PageWriters<'scope, 'env> {
    scope: &'scope std::thread::Scope<'scope, 'env>,
    sink: &'env PageSink<'env>,
    stopped: &'env std::sync::atomic::AtomicBool,
    pages: &'env std::sync::Mutex<std::sync::mpsc::Receiver<(usize, Page)>>,
    reports: std::sync::mpsc::Sender<(usize, Result<PageReport>)>,
    handles: Vec<std::thread::ScopedJoinHandle<'scope, ()>>,
    max: usize,
}

#[cfg(not(target_arch = "wasm32"))]
impl PageWriters<'_, '_> {
    fn spawn(&mut self) {
        let (sink, stopped, pages) = (self.sink, self.stopped, self.pages);
        let reports = self.reports.clone();
        self.handles.push(self.scope.spawn(move || {
            loop {
                // Take the lock only to receive, not while writing.
                let next = pages
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .recv();
                let Ok((sequence, page)) = next else { break };
                let report = sink.write_page_file(page);
                if report.is_err() {
                    stopped.store(true, std::sync::atomic::Ordering::Relaxed);
                }
                if reports.send((sequence, report)).is_err() {
                    break;
                }
            }
        }));
    }

    fn join(self) {
        drop(self.reports);
        for handle in self.handles {
            handle
                .join()
                .unwrap_or_else(|panic| std::panic::resume_unwind(panic));
        }
    }
}

/// How many pages in a row the reader must find every writer busy, with a
/// page already waiting, before another writer starts.
#[cfg(not(target_arch = "wasm32"))]
const BUSY_PAGES_BEFORE_A_WRITER: usize = 8;

/// Hands pages to the writer threads of [`convert_path_with_page_writer`],
/// numbered in the order the reader gave them.
#[cfg(not(target_arch = "wasm32"))]
struct DispatchingSink<'scope, 'env> {
    sender: Option<std::sync::mpsc::SyncSender<(usize, Page)>>,
    writers: PageWriters<'scope, 'env>,
    busy_pages: usize,
    sent: usize,
    max_pages: usize,
    over_limit: bool,
}

#[cfg(not(target_arch = "wasm32"))]
impl PageConsumer for DispatchingSink<'_, '_> {
    fn consume(&mut self, page: Page) -> Result<()> {
        use std::sync::mpsc::TrySendError;

        if self
            .writers
            .stopped
            .load(std::sync::atomic::Ordering::Relaxed)
        {
            return Err(self.writer_stopped());
        }
        if self.sent >= self.max_pages {
            self.over_limit = true;
            return Err(page_limit_error(self.max_pages));
        }
        let Some(sender) = &self.sender else {
            return Err(self.writer_stopped());
        };
        let item = (self.sent, page);
        let sent = match sender.try_send(item) {
            Ok(()) => {
                self.busy_pages = 0;
                Ok(())
            }
            Err(TrySendError::Full(item)) => {
                // Every writer is busy and one page already waits.
                self.busy_pages += 1;
                if self.busy_pages >= BUSY_PAGES_BEFORE_A_WRITER
                    && self.writers.handles.len() < self.writers.max
                {
                    self.writers.spawn();
                    self.busy_pages = 0;
                }
                sender.send(item).map_err(drop)
            }
            Err(TrySendError::Disconnected(_)) => Err(()),
        };
        match sent {
            Ok(()) => {
                self.sent += 1;
                Ok(())
            }
            Err(()) => Err(self.writer_stopped()),
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl DispatchingSink<'_, '_> {
    /// A writer stopped on an error, which is what is reported.
    fn writer_stopped(&mut self) -> Error {
        self.sender = None;
        Error::InvalidInput("the page writer stopped".into())
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn convert_path_into(
    input: &Path,
    output_directory: &Path,
    report_directory: &Path,
    options: &ConvertOptions,
) -> Result<ConversionReport> {
    let started = Instant::now();
    let (format, input_bytes, warnings, pages) =
        convert_path_with_page_writer(input, output_directory, options)?;
    let largest_page_ir_bytes = pages
        .iter()
        .map(|page| page.estimated_ir_bytes)
        .max()
        .unwrap_or(0);
    let report = ConversionReport {
        converter: "document-svg",
        version: env!("CARGO_PKG_VERSION"),
        source: input.to_string_lossy().into_owned(),
        source_format: format,
        output_directory: report_directory.to_string_lossy().into_owned(),
        elapsed_ms: started.elapsed().as_millis(),
        input_bytes,
        page_count: pages.len(),
        largest_page_ir_bytes,
        pages,
        warnings,
    };
    let manifest_path = output_directory.join("conversion.json");
    let mut manifest = create_private_new_file(&manifest_path)?;
    {
        let mut writer = BufWriter::new(&mut manifest);
        serde_json::to_writer_pretty(&mut writer, &report)?;
        writer.write_all(b"\n")?;
        writer.flush()?;
    }
    Ok(report)
}

/// The pages of a document as the page model, before they are written as SVG.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) struct ConvertedPages {
    pub(crate) source_format: SourceFormat,
    pub(crate) pages: Vec<Page>,
    pub(crate) warnings: Vec<String>,
}

/// Reads `input` into the page model through [`convert_path_with`], with the
/// same readers and limits as [`convert_path`], keeping the pages in memory
/// instead of writing SVG.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn convert_path_to_pages(
    input: &Path,
    options: &ConvertOptions,
) -> Result<ConvertedPages> {
    let max_pages = options.max_pages;
    let mut pages = Vec::new();
    let mut sink = FnPageConsumer(|page: Page| {
        if pages.len() >= max_pages {
            return Err(Error::LimitExceeded(format!(
                "page count exceeds {max_pages}"
            )));
        }
        pages.push(page);
        Ok(())
    });
    let (source_format, _, warnings) = convert_path_with(input, options, &mut sink)?;
    if pages.is_empty() {
        return Err(Error::InvalidInput(
            "input contains no renderable pages".into(),
        ));
    }
    Ok(ConvertedPages {
        source_format,
        pages,
        warnings,
    })
}

/// The page warning [`convert_bytes`] adds when a text-span limit stopped the
/// page's text layer short: the page is complete, its `text_spans` are not.
pub const TEXT_LAYER_LIMIT_WARNING: &str = "browser text selection/search layer reached its safety limit; later text may not be searchable or selectable";

/// Output bounds for [`convert_bytes`]. These limits cover generated SVG and
/// selectable/searchable text geometry; input, expanded ZIP parts, XML events,
/// and page count are bounded by [`ConvertOptions`].
#[derive(Clone, Copy, Debug)]
pub struct ByteConvertLimits {
    pub max_page_svg_bytes: usize,
    pub max_total_svg_bytes: usize,
    pub max_page_text_spans: usize,
    pub max_total_text_spans: usize,
    pub max_total_text_bytes: usize,
}

impl Default for ByteConvertLimits {
    fn default() -> Self {
        Self {
            max_page_svg_bytes: 64 * 1024 * 1024,
            max_total_svg_bytes: 256 * 1024 * 1024,
            max_page_text_spans: 5_000,
            max_total_text_spans: 50_000,
            max_total_text_bytes: 8 * 1024 * 1024,
        }
    }
}

/// One self-contained SVG page produced by [`convert_bytes`].
#[derive(Clone, Debug, Serialize)]
pub struct SvgPage {
    pub number: usize,
    pub svg: String,
    pub width_points: f64,
    pub height_points: f64,
    pub node_count: usize,
    pub warning_count: usize,
    pub warnings: Vec<String>,
    pub estimated_ir_bytes: usize,
    pub text_spans: Vec<TextSpan>,
}

/// Approximate selectable/searchable text geometry associated with a page.
/// Coordinates and transforms use SVG user units (points).
#[derive(Clone, Debug, Serialize)]
pub struct TextSpan {
    pub text: String,
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    pub font_size: f64,
    pub transform: Matrix,
}

/// Document-level conversion details returned after all pages are emitted.
#[derive(Clone, Debug, Serialize)]
pub struct ByteConversionReport {
    pub converter: &'static str,
    pub version: &'static str,
    pub source: String,
    pub source_format: SourceFormat,
    pub elapsed_ms: u128,
    pub input_bytes: u64,
    pub page_count: usize,
    pub largest_page_ir_bytes: usize,
    pub warnings: Vec<String>,
}

/// Convert a supported document directly from memory and emit completed pages
/// as soon as they are rendered. This API is designed for browser/WASM and
/// server preview callers that should not need temporary files.
pub fn convert_bytes<F>(
    file_name: &str,
    bytes: &[u8],
    options: &ConvertOptions,
    limits: ByteConvertLimits,
    mut on_page: F,
) -> Result<ByteConversionReport>
where
    F: FnMut(SvgPage) -> Result<()>,
{
    let started = Instant::now();
    if bytes.len() as u64 > options.max_input_bytes {
        return Err(Error::LimitExceeded(format!(
            "input is {} bytes; maximum is {} bytes",
            bytes.len(),
            options.max_input_bytes
        )));
    }
    if options.jobs == 0 {
        return Err(Error::InvalidInput("jobs must be at least 1".into()));
    }
    if limits.max_page_svg_bytes == 0
        || limits.max_total_svg_bytes == 0
        || limits.max_page_text_spans == 0
        || limits.max_total_text_spans == 0
        || limits.max_total_text_bytes == 0
    {
        return Err(Error::InvalidInput(
            "SVG and text-layer output limits must be greater than zero".into(),
        ));
    }
    let mut sink = BytePageSink::new(options, limits, &mut on_page);
    let (format, warnings) = convert_bytes_with(file_name, bytes, options, &mut sink)?;
    let (page_count, largest_page_ir_bytes, emitted_warnings) = sink.finish()?;
    let mut warnings = warnings;
    warnings.extend(emitted_warnings);
    warnings.sort();
    warnings.dedup();
    Ok(ByteConversionReport {
        converter: "document-svg",
        version: env!("CARGO_PKG_VERSION"),
        source: file_name.to_owned(),
        source_format: format,
        elapsed_ms: started.elapsed().as_millis(),
        input_bytes: bytes.len() as u64,
        page_count,
        largest_page_ir_bytes,
        warnings,
    })
}

/// Detects the in-memory format of `bytes` and hands every page it draws to
/// `sink`, returning the format and the document warnings.
pub(crate) fn convert_bytes_with(
    file_name: &str,
    bytes: &[u8],
    options: &ConvertOptions,
    sink: &mut dyn PageConsumer,
) -> Result<(SourceFormat, Vec<String>)> {
    if bytes.len() as u64 > options.max_input_bytes {
        return Err(Error::LimitExceeded(format!(
            "input is {} bytes; maximum is {} bytes",
            bytes.len(),
            options.max_input_bytes
        )));
    }
    if options.jobs == 0 {
        return Err(Error::InvalidInput("jobs must be at least 1".into()));
    }
    let format = detect_in_memory_format(file_name, bytes)?;
    let warnings = match format {
        SourceFormat::Pdf => crate::pdf::convert_bytes(bytes, options, sink)?,
        SourceFormat::Docx => crate::ooxml::docx::convert_bytes(bytes, options, sink)?,
        SourceFormat::Xlsx => crate::ooxml::xlsx::convert_bytes(bytes, options, sink)?,
        SourceFormat::Pptx => crate::ooxml::pptx::convert_bytes(bytes, options, sink)?,
        SourceFormat::FlatOpc => crate::document::flatopc::convert_bytes(bytes, options, sink)?,
        _ => {
            return Err(Error::Unsupported(format!(
                "in-memory preview does not support {}",
                format
            )));
        }
    };
    Ok((format, warnings))
}

pub(crate) fn detect_in_memory_format(file_name: &str, bytes: &[u8]) -> Result<SourceFormat> {
    if bytes.starts_with(b"%PDF-") {
        return Ok(SourceFormat::Pdf);
    }
    let extension = Path::new(file_name)
        .extension()
        .and_then(|value| value.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    match extension.as_str() {
        "pdf" => Ok(SourceFormat::Pdf),
        "docx" | "docm" | "dotx" | "dotm" => Ok(SourceFormat::Docx),
        "xlsx" | "xlsm" | "xltx" | "xltm" | "xlam" => Ok(SourceFormat::Xlsx),
        "pptx" | "pptm" | "potx" | "potm" | "ppsx" | "ppam" | "sldx" | "sldm" => {
            Ok(SourceFormat::Pptx)
        }
        "flatopc" | "fopc" => Ok(SourceFormat::FlatOpc),
        _ => {
            if crate::document::flatopc::looks_like_prefix(bytes) {
                return Ok(SourceFormat::FlatOpc);
            }
            // Anything that is not a ZIP package is not a format read from
            // memory: say so, rather than report a ZIP error for a DXF.
            let Ok(mut package) =
                crate::ooxml::ZipPackage::from_reader(Cursor::new(bytes), 1024 * 1024)
            else {
                return Err(Error::Unsupported(format!(
                    "in-memory conversion reads PDF, DOCX, XLSX, PPTX and Flat OPC; {file_name:?} is none of them"
                )));
            };
            if package.contains("word/document.xml") {
                Ok(SourceFormat::Docx)
            } else if package.contains("xl/workbook.xml") {
                Ok(SourceFormat::Xlsx)
            } else if package.contains("ppt/presentation.xml") {
                Ok(SourceFormat::Pptx)
            } else {
                Err(Error::Unsupported(format!(
                    "cannot determine a supported in-memory format for {file_name:?}"
                )))
            }
        }
    }
}

struct BytePageSink<'a, F> {
    svg_options: SvgOptions,
    max_pages: usize,
    max_page_svg_bytes: usize,
    max_total_svg_bytes: usize,
    total_svg_bytes: usize,
    max_page_text_spans: usize,
    max_total_text_spans: usize,
    max_total_text_bytes: usize,
    total_text_spans: usize,
    total_text_bytes: usize,
    pages_emitted: usize,
    largest_page_ir_bytes: usize,
    warnings: Vec<String>,
    on_page: &'a mut F,
}

impl<'a, F> BytePageSink<'a, F> {
    fn new(options: &ConvertOptions, limits: ByteConvertLimits, on_page: &'a mut F) -> Self {
        Self {
            svg_options: SvgOptions {
                include_metadata: options.include_metadata,
                precision: options.precision,
            },
            max_pages: options.max_pages,
            max_page_svg_bytes: limits.max_page_svg_bytes,
            max_total_svg_bytes: limits.max_total_svg_bytes,
            total_svg_bytes: 0,
            max_page_text_spans: limits.max_page_text_spans,
            max_total_text_spans: limits.max_total_text_spans,
            max_total_text_bytes: limits.max_total_text_bytes,
            total_text_spans: 0,
            total_text_bytes: 0,
            pages_emitted: 0,
            largest_page_ir_bytes: 0,
            warnings: Vec::new(),
            on_page,
        }
    }

    fn finish(self) -> Result<(usize, usize, Vec<String>)> {
        if self.pages_emitted == 0 {
            return Err(Error::InvalidInput(
                "input contains no renderable pages".into(),
            ));
        }
        Ok((
            self.pages_emitted,
            self.largest_page_ir_bytes,
            self.warnings,
        ))
    }
}

impl<F> PageConsumer for BytePageSink<'_, F>
where
    F: FnMut(SvgPage) -> Result<()>,
{
    fn consume(&mut self, mut page: Page) -> Result<()> {
        page.drop_undrawable();
        if self.pages_emitted >= self.max_pages {
            return Err(Error::LimitExceeded(format!(
                "page count exceeds {}",
                self.max_pages
            )));
        }
        let mut writer = LimitedBuffer::new(self.max_page_svg_bytes);
        let (write_result, estimated_ir_bytes) =
            with_page_estimate(&page, || write_page(&page, &mut writer, self.svg_options));
        let remaining_spans = self
            .max_total_text_spans
            .saturating_sub(self.total_text_spans)
            .min(self.max_page_text_spans);
        let remaining_text_bytes = self
            .max_total_text_bytes
            .saturating_sub(self.total_text_bytes);
        let (text_spans, text_was_truncated) =
            extract_text_spans(&page, remaining_spans, remaining_text_bytes);
        let text_bytes = text_spans.iter().map(|span| span.text.len()).sum::<usize>();
        self.total_text_spans += text_spans.len();
        self.total_text_bytes += text_bytes;
        self.largest_page_ir_bytes = self.largest_page_ir_bytes.max(estimated_ir_bytes);
        let mut page_warnings = page.warnings.clone();
        if text_was_truncated {
            page_warnings.push(TEXT_LAYER_LIMIT_WARNING.into());
        }
        self.warnings.extend(page_warnings.iter().cloned());
        if writer.exceeded {
            return Err(Error::LimitExceeded(format!(
                "SVG page {} exceeds the {} byte preview limit",
                page.number, self.max_page_svg_bytes
            )));
        }
        write_result?;
        let svg_bytes = writer.bytes;
        let new_total = self
            .total_svg_bytes
            .checked_add(svg_bytes.len())
            .ok_or_else(|| Error::LimitExceeded("total SVG output size overflowed".into()))?;
        if new_total > self.max_total_svg_bytes {
            return Err(Error::LimitExceeded(format!(
                "SVG output exceeds the {} byte total preview limit",
                self.max_total_svg_bytes
            )));
        }
        let svg = String::from_utf8(svg_bytes).map_err(|error| {
            Error::InvalidInput(format!("SVG writer produced invalid UTF-8: {error}"))
        })?;
        self.total_svg_bytes = new_total;
        self.pages_emitted += 1;
        (self.on_page)(SvgPage {
            number: page.number,
            svg,
            width_points: page.width,
            height_points: page.height,
            node_count: page.nodes.len(),
            warning_count: page_warnings.len(),
            warnings: page_warnings,
            estimated_ir_bytes,
            text_spans,
        })
    }
}

fn extract_text_spans(
    page: &Page,
    max_spans: usize,
    max_text_bytes: usize,
) -> (Vec<TextSpan>, bool) {
    fn visit(
        nodes: &[Node],
        parent_transform: Matrix,
        output: &mut Vec<TextSpan>,
        text_bytes: &mut usize,
        limits @ (max_spans, max_text_bytes): (usize, usize),
        truncated: &mut bool,
        replaced: &mut Option<usize>,
    ) {
        for node in nodes {
            if *truncated {
                return;
            }
            match node {
                Node::Text {
                    x,
                    y,
                    runs,
                    anchor,
                    transform,
                    meta,
                    ..
                } => {
                    let drawn = runs.iter().map(|run| run.text.as_str()).collect::<String>();
                    if drawn.is_empty() {
                        continue;
                    }
                    let transform = compose(parent_transform, *transform);
                    if meta.actual_text.as_deref() == Some("") {
                        // The span before it stands for this text too.
                        if let Some(span) = replaced.and_then(|index| output.get_mut(index)) {
                            let width = runs.iter().map(estimated_run_width).sum::<f64>();
                            extend_span(span, transform, [*x + width, *y]);
                        }
                        continue;
                    }
                    let text = meta.actual_text.clone().unwrap_or(drawn);
                    let Some(next_text_bytes) = text_bytes.checked_add(text.len()) else {
                        *truncated = true;
                        return;
                    };
                    if output.len() >= max_spans || next_text_bytes > max_text_bytes {
                        *truncated = true;
                        return;
                    }
                    *text_bytes = next_text_bytes;
                    let width = runs.iter().map(estimated_run_width).sum::<f64>();
                    let font_size = runs
                        .iter()
                        .map(|run| run.font_size)
                        .filter(|size| size.is_finite() && *size > 0.0)
                        .fold(0.0_f64, f64::max)
                        .max(1.0);
                    let left = match anchor {
                        TextAnchor::Start => *x,
                        TextAnchor::Middle => *x - width / 2.0,
                        TextAnchor::End => *x - width,
                    };
                    *replaced = meta.actual_text.is_some().then_some(output.len());
                    output.push(TextSpan {
                        text,
                        x: left,
                        y: *y - font_size * 0.85,
                        width: width.max(font_size * 0.25),
                        height: font_size * 1.35,
                        font_size,
                        transform,
                    });
                }
                Node::Group {
                    nodes, transform, ..
                } => visit(
                    nodes,
                    compose(parent_transform, *transform),
                    output,
                    text_bytes,
                    limits,
                    truncated,
                    replaced,
                ),
                Node::Path { .. } | Node::Image { .. } => {}
            }
        }
    }

    /// Widens `span` to `end`, a point of `transform`, if that is further
    /// along the span's own baseline.
    fn extend_span(span: &mut TextSpan, transform: Matrix, end: [f64; 2]) {
        let [a, b, c, d, e, f] = span.transform;
        let determinant = a * d - b * c;
        if determinant.abs() <= 1e-15 {
            return;
        }
        let page_x = transform[0] * end[0] + transform[2] * end[1] + transform[4] - e;
        let page_y = transform[1] * end[0] + transform[3] * end[1] + transform[5] - f;
        let x = (d * page_x - c * page_y) / determinant;
        let y = (a * page_y - b * page_x) / determinant;
        let baseline = span.y + span.font_size * 0.85;
        if (y - baseline).abs() <= span.font_size * 0.2 && x.is_finite() {
            span.width = span.width.max(x - span.x);
        }
    }

    fn estimated_run_width(run: &crate::ir::TextRun) -> f64 {
        if let Some(width) = run
            .target_advance
            .filter(|width| width.is_finite() && *width > 0.0)
        {
            return width;
        }
        if run.glyph_x_offsets.len() > 1 {
            let first = run.glyph_x_offsets[0];
            let last = *run.glyph_x_offsets.last().unwrap_or(&first);
            let trailing = run.font_size * 0.55;
            return (last - first).abs() + trailing;
        }
        run.text
            .chars()
            .map(|character| {
                let code = u32::from(character);
                if matches!(code, 0x2e80..=0x9fff | 0xac00..=0xd7af | 0xf900..=0xfaff | 0x1f000..=0x1faff) {
                    run.font_size
                } else if character.is_whitespace() {
                    run.font_size * 0.3
                } else {
                    run.font_size * 0.55
                }
            })
            .sum()
    }

    let mut spans = Vec::new();
    let mut text_bytes = 0;
    let mut truncated = false;
    visit(
        &page.nodes,
        IDENTITY,
        &mut spans,
        &mut text_bytes,
        (max_spans, max_text_bytes),
        &mut truncated,
        &mut None,
    );
    (spans, truncated)
}

struct LimitedBuffer {
    bytes: Vec<u8>,
    limit: usize,
    exceeded: bool,
}

impl LimitedBuffer {
    fn new(limit: usize) -> Self {
        Self {
            bytes: Vec::with_capacity(limit.min(64 * 1024)),
            limit,
            exceeded: false,
        }
    }
}

impl Write for LimitedBuffer {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        if self
            .bytes
            .len()
            .checked_add(bytes.len())
            .is_none_or(|size| size > self.limit)
        {
            self.exceeded = true;
            return Err(std::io::Error::other("SVG output limit exceeded"));
        }
        self.bytes.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

pub(crate) trait PageConsumer {
    fn consume(&mut self, page: Page) -> Result<()>;
}

/// A sink that hands each finished page to a closure, after the same
/// clean-up the SVG writers apply.
pub(crate) struct FnPageConsumer<F>(pub F);

impl<F> PageConsumer for FnPageConsumer<F>
where
    F: FnMut(Page) -> Result<()>,
{
    fn consume(&mut self, mut page: Page) -> Result<()> {
        page.drop_undrawable();
        (self.0)(page)
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) struct PageSink<'a> {
    output_directory: &'a Path,
    svg_options: SvgOptions,
    reports: Vec<PageReport>,
    max_pages: usize,
    svgz: bool,
}

#[cfg(not(target_arch = "wasm32"))]
impl<'a> PageSink<'a> {
    pub(crate) fn new(output_directory: &'a Path, options: &ConvertOptions) -> Self {
        let reports = Vec::with_capacity(options.max_pages.min(1024));
        Self {
            output_directory,
            svg_options: SvgOptions {
                include_metadata: options.include_metadata,
                precision: options.precision,
            },
            reports,
            max_pages: options.max_pages,
            svgz: options.svgz,
        }
    }

    pub(crate) fn finish(self) -> Result<Vec<PageReport>> {
        if self.reports.is_empty() {
            return Err(Error::InvalidInput(
                "input contains no renderable pages".into(),
            ));
        }
        Ok(self.reports)
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl PageConsumer for PageSink<'_> {
    fn consume(&mut self, page: Page) -> Result<()> {
        if self.reports.len() >= self.max_pages {
            return Err(page_limit_error(self.max_pages));
        }
        let report = self.write_page_file(page)?;
        self.reports.push(report);
        Ok(())
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn page_limit_error(max_pages: usize) -> Error {
    Error::LimitExceeded(format!("page count exceeds {max_pages}"))
}

#[cfg(not(target_arch = "wasm32"))]
impl PageSink<'_> {
    /// Write one page to its own file and describe it. Pages go to separate
    /// files, so several threads can write pages at once.
    fn write_page_file(&self, mut page: Page) -> Result<PageReport> {
        page.drop_undrawable();
        let extension = if self.svgz { "svgz" } else { "svg" };
        let file_name = format!("page-{:04}.{extension}", page.number);
        let final_path = self.output_directory.join(&file_name);
        let mut file = create_private_new_file(&final_path)?;
        let (written, estimated_ir_bytes) = with_page_estimate(&page, || -> Result<()> {
            let mut writer = BufWriter::with_capacity(64 * 1024, &mut file);
            if self.svgz {
                let mut encoder = crate::svgz::encoder(&mut writer);
                write_page(&page, &mut encoder, self.svg_options)?;
                encoder.finish()?;
            } else {
                write_page(&page, &mut writer, self.svg_options)?;
            }
            writer.flush()?;
            Ok(())
        });
        written?;
        Ok(PageReport {
            number: page.number,
            svg: file_name,
            width_points: page.width,
            height_points: page.height,
            node_count: page.nodes.len(),
            warning_count: page.warnings.len(),
            warnings: page.warnings,
            estimated_ir_bytes,
            source_report: page.source_report,
        })
    }
}

/// Pages with at least this many top-level nodes have their serialized size
/// counted on a second thread while the SVG is written; below it the thread
/// costs more than it saves.
#[cfg(not(target_arch = "wasm32"))]
const PARALLEL_ESTIMATE_MIN_NODES: usize = 64;

/// Run `write` and count `page`'s serialized size, side by side when the
/// page is large enough for that to pay. Counting serializes the whole page
/// to JSON, which took a fifth of converting a large CSV and an eighth of an
/// XLSX when it ran after writing. The count is the same either way.
fn with_page_estimate<T>(page: &Page, write: impl FnOnce() -> T) -> (T, usize) {
    #[cfg(not(target_arch = "wasm32"))]
    if page.nodes.len() >= PARALLEL_ESTIMATE_MIN_NODES {
        return std::thread::scope(|scope| {
            let estimate = scope.spawn(|| estimate_page_bytes(page));
            let written = write();
            let estimated = estimate
                .join()
                .unwrap_or_else(|panic| std::panic::resume_unwind(panic));
            (written, estimated)
        });
    }
    let written = write();
    (written, estimate_page_bytes(page))
}

fn estimate_page_bytes(page: &Page) -> usize {
    // Keep the existing serialized-size metric without allocating a second
    // copy of image data and paths for every page.
    let mut counter = ByteCounter::default();
    serde_json::to_writer(&mut counter, page).map_or(0, |()| counter.0)
}

#[derive(Default)]
struct ByteCounter(usize);

impl Write for ByteCounter {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0 = self
            .0
            .checked_add(bytes.len())
            .ok_or_else(|| std::io::Error::other("serialized page size overflow"))?;
        Ok(bytes.len())
    }

    // serde_json writes a page a few bytes at a time; the default
    // `write_all` loop around `write` was half the cost of counting.
    #[inline]
    fn write_all(&mut self, bytes: &[u8]) -> std::io::Result<()> {
        self.write(bytes).map(|_| ())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(not(target_arch = "wasm32"))]
    fn two_page_pdf() -> std::path::PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("samples/source/sample.pdf")
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn the_page_writer_writes_every_page_in_order() {
        let directory = tempfile::tempdir().unwrap();
        let report = convert_path_into(
            &two_page_pdf(),
            directory.path(),
            directory.path(),
            &ConvertOptions::default(),
        )
        .unwrap();
        let names = report
            .pages
            .iter()
            .map(|page| page.svg.as_str())
            .collect::<Vec<_>>();
        assert_eq!(names, ["page-0001.svg", "page-0002.svg"]);
        assert!(directory.path().join("page-0002.svg").is_file());
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn an_error_writing_a_page_is_the_one_reported() {
        let directory = tempfile::tempdir().unwrap();
        fs::write(directory.path().join("page-0001.svg"), "taken").unwrap();
        let error = convert_path_into(
            &two_page_pdf(),
            directory.path(),
            directory.path(),
            &ConvertOptions::default(),
        )
        .unwrap_err();
        assert!(
            matches!(&error, Error::Io(io) if io.kind() == std::io::ErrorKind::AlreadyExists),
            "{error}"
        );
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn an_error_reading_the_input_is_the_one_reported() {
        let directory = tempfile::tempdir().unwrap();
        let input = directory.path().join("broken.pdf");
        fs::write(&input, b"%PDF-1.7\nnot a document").unwrap();
        let output = directory.path().join("out");
        fs::create_dir(&output).unwrap();
        let error = convert_path_into(&input, &output, &output, &ConvertOptions::default())
            .unwrap_err()
            .to_string();
        assert!(!error.contains("no renderable pages"), "{error}");
        assert!(!error.contains("page writer stopped"), "{error}");
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn long_text(directory: &Path) -> std::path::PathBuf {
        let input = directory.join("long.txt");
        let lines = (0..600)
            .map(|line| format!("line {line}\n"))
            .collect::<String>();
        fs::write(&input, lines).unwrap();
        input
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn several_page_writers_write_the_same_pages_in_order() {
        let directory = tempfile::tempdir().unwrap();
        let input = long_text(directory.path());
        let one = directory.path().join("one");
        let four = directory.path().join("four");
        fs::create_dir(&one).unwrap();
        fs::create_dir(&four).unwrap();
        let options = ConvertOptions::default();
        let (_, _, _, alone) =
            convert_path_with_page_writers(&input, &one, &options, 1, 1).unwrap();
        let (_, _, _, together) =
            convert_path_with_page_writers(&input, &four, &options, 4, 4).unwrap();
        assert!(alone.len() > 8, "{}", alone.len());
        let names = together
            .iter()
            .map(|page| page.svg.clone())
            .collect::<Vec<_>>();
        let expected = (1..=alone.len())
            .map(|number| format!("page-{number:04}.svg"))
            .collect::<Vec<_>>();
        assert_eq!(names, expected);
        assert_eq!(
            serde_json::to_value(&alone).unwrap(),
            serde_json::to_value(&together).unwrap()
        );
        for name in &names {
            assert_eq!(
                fs::read(one.join(name)).unwrap(),
                fs::read(four.join(name)).unwrap(),
                "{name}"
            );
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn several_page_writers_report_the_error_on_a_page() {
        let directory = tempfile::tempdir().unwrap();
        let input = long_text(directory.path());
        let output = directory.path().join("out");
        fs::create_dir(&output).unwrap();
        fs::write(output.join("page-0005.svg"), "taken").unwrap();
        let error =
            convert_path_with_page_writers(&input, &output, &ConvertOptions::default(), 4, 4)
                .unwrap_err();
        assert!(
            matches!(&error, Error::Io(io) if io.kind() == std::io::ErrorKind::AlreadyExists),
            "{error}"
        );
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn several_page_writers_keep_the_page_limit() {
        let directory = tempfile::tempdir().unwrap();
        let input = long_text(directory.path());
        let output = directory.path().join("out");
        fs::create_dir(&output).unwrap();
        let options = ConvertOptions {
            max_pages: 3,
            ..ConvertOptions::default()
        };
        let error = convert_path_with_page_writers(&input, &output, &options, 4, 4).unwrap_err();
        assert!(
            matches!(&error, Error::LimitExceeded(message) if message == "page count exceeds 3"),
            "{error}"
        );
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn staged_file_copy_preserves_bytes_and_never_overwrites() {
        let directory = tempfile::tempdir().unwrap();
        let source = directory.path().join("source.svg");
        let destination = directory.path().join("destination.svg");
        fs::write(&source, b"<svg/>").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&source, fs::Permissions::from_mode(0o600)).unwrap();
        }

        copy_staged_file(&source, &destination).unwrap();
        assert_eq!(fs::read(&destination).unwrap(), b"<svg/>");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(&destination).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
        assert!(copy_staged_file(&source, &destination).is_err());
        assert_eq!(fs::read(&destination).unwrap(), b"<svg/>");
    }

    #[test]
    fn format_sniffing_reads_only_a_small_prefix_of_large_json() {
        let directory = tempfile::tempdir().unwrap();
        let input = directory.path().join("large.json");
        let mut file = std::fs::File::create(&input).unwrap();
        file.write_all(br#"{"type":"bar","labels":[],"series":[]}"#)
            .unwrap();
        file.set_len(512 * 1024 * 1024).unwrap();

        assert_eq!(
            read_format_prefix(&input).unwrap().len(),
            FORMAT_SNIFF_BYTES as usize
        );
        assert_eq!(SourceFormat::detect(&input).unwrap(), SourceFormat::Chart);
    }

    #[test]
    fn limited_file_reader_stops_at_the_configured_budget() {
        let directory = tempfile::tempdir().unwrap();
        let input = directory.path().join("growing.txt");
        fs::write(&input, b"12345").unwrap();

        assert!(matches!(
            read_limited_file(&input, 4, "test input"),
            Err(Error::LimitExceeded(message)) if message.contains("test input")
        ));
        assert_eq!(
            read_limited_file(&input, 5, "test input").unwrap(),
            b"12345"
        );
    }

    #[test]
    fn page_size_counter_matches_serialized_bytes_without_retaining_json() {
        let mut page = Page::new(1, 612.0, 792.0, "test");
        page.title = "日本語 / 中文 / quotes: \" \\ \n".into();
        page.description = "large path or image data".repeat(100_000);
        page.warnings.push("control: \t\r".into());
        assert_eq!(
            estimate_page_bytes(&page),
            serde_json::to_vec(&page).unwrap().len()
        );
    }

    #[test]
    fn zip_entry_markers_pick_the_earliest_format_marked() {
        use std::io::Write;
        fn archive(entries: &[&str]) -> Vec<crate::ooxml::ZipEntryInfo> {
            let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
            for name in entries {
                if let Some(folder) = name.strip_suffix('/') {
                    writer
                        .add_directory(folder, zip::write::SimpleFileOptions::default())
                        .unwrap();
                } else {
                    writer
                        .start_file(*name, zip::write::SimpleFileOptions::default())
                        .unwrap();
                    writer.write_all(b"x").unwrap();
                }
            }
            crate::ooxml::ZipPackage::from_reader(writer.finish().unwrap(), 1)
                .unwrap()
                .entries()
                .unwrap()
        }
        let cases: &[(&[&str], Option<SourceFormat>)] = &[
            (&["book.fb2", "word/document.xml"], Some(SourceFormat::Docx)),
            (
                &["3D/3dmodel.model", "xl/workbook.bin"],
                Some(SourceFormat::Xlsb),
            ),
            (
                &["META-INF/container.xml", "doc.kml"],
                Some(SourceFormat::Epub),
            ),
            (&["map.KML"], Some(SourceFormat::Kmz)),
            (&["model.ifc"], Some(SourceFormat::IfcZip)),
            (&["nested/model.ifc"], None),
            (&["book.fb2/"], None),
            (&["readme.txt"], None),
        ];
        for (entries, expected) in cases {
            assert_eq!(
                sniff_zip_entries(&archive(entries)),
                *expected,
                "{entries:?}"
            );
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn content_sniffing_keeps_formats_whose_extension_was_removed() {
        let directory = tempfile::tempdir().unwrap();
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let cases = [
            ("tests/fixtures/code-media-kite.svg", SourceFormat::Svg),
            ("tests/fixtures/odt_image.odt", SourceFormat::Odt),
            ("tests/fixtures/ods_image.ods", SourceFormat::Ods),
            ("tests/fixtures/odp_image.odp", SourceFormat::Odp),
            ("tests/fixtures/sample.sxw", SourceFormat::Odt),
            ("tests/fixtures/rtf_image.rtf", SourceFormat::Rtf),
            ("samples/source/sample.puml", SourceFormat::PlantUml),
            ("tests/fixtures/sample.k8s.json", SourceFormat::Kubernetes),
        ];
        for (index, (fixture, expected)) in cases.into_iter().enumerate() {
            let bare = directory.path().join(format!("input{index}"));
            fs::copy(root.join(fixture), &bare).unwrap();
            assert_eq!(SourceFormat::detect(&bare).unwrap(), expected, "{fixture}");
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn zip_sniffers_need_the_zip_signature_at_the_start_of_the_file() {
        use std::io::Write;
        fn package(parts: &[(&str, &str)]) -> Vec<u8> {
            let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
            for (name, data) in parts {
                writer
                    .start_file(*name, zip::write::SimpleFileOptions::default())
                    .unwrap();
                writer.write_all(data.as_bytes()).unwrap();
            }
            writer.finish().unwrap().into_inner()
        }
        /// (format, its sniffer, the parts of a minimal package of it)
        type Case = (
            &'static str,
            fn(&Path) -> bool,
            &'static [(&'static str, &'static str)],
        );
        const AASX_RELS: &str = r#"<Relationships><Relationship Id="r" Type="http://admin-shell.io/aasx/relationships/aasx-origin" Target="/aasx/aasx-origin"/></Relationships>"#;
        let cases: &[Case] = &[
            (
                "AASX",
                crate::document::aasx::looks_like_archive,
                &[("_rels/.rels", AASX_RELS)],
            ),
            (
                "BCF",
                crate::document::bcf::looks_like_archive,
                &[("bcf.version", "<Version/>"), ("t/markup.bcf", "<Markup/>")],
            ),
            (
                "IDML",
                crate::document::idml::looks_like_archive,
                &[("designmap.xml", "<Document/>")],
            ),
            (
                "OMEX",
                crate::document::omex::looks_like_archive,
                &[("manifest.xml", "<omexManifest/>")],
            ),
            (
                "HWPX",
                crate::document::hwpx::looks_like_hwpx_archive,
                &[("Contents/section0.xml", "<sec/>")],
            ),
            (
                "XMind",
                crate::document::xmind::looks_like_xmind_archive,
                &[("content.xml", "<xmap-content/>")],
            ),
            (
                "WACZ",
                crate::document::wacz::looks_like_archive,
                &[("datapackage.json", "{}"), ("pages/pages.jsonl", "")],
            ),
            (
                "iWork",
                crate::document::iwork::looks_like_archive,
                &[("Index/Document.iwa", "")],
            ),
        ];
        let directory = tempfile::tempdir().unwrap();
        for (index, (format, sniffer, parts)) in cases.iter().enumerate() {
            let archive = package(parts);
            let path = directory.path().join(format!("plain{index}"));
            fs::write(&path, &archive).unwrap();
            assert!(sniffer(&path), "{format}: the package itself");
            // The same package behind other bytes is not taken for one: the
            // file is not read past its first four bytes.
            let mut prefixed = b"MZ not a zip header".to_vec();
            prefixed.extend_from_slice(&archive);
            let path = directory.path().join(format!("prefixed{index}"));
            fs::write(&path, &prefixed).unwrap();
            assert!(!sniffer(&path), "{format}: a package behind other bytes");
            let path = directory.path().join(format!("text{index}"));
            fs::write(&path, "designmap.xml manifest.xml content.xml PK\x05\x06").unwrap();
            assert!(!sniffer(&path), "{format}: text");
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_zip_with_another_formats_content_xml_is_not_sniffed_as_xmind() {
        use std::io::Write;
        let directory = tempfile::tempdir().unwrap();
        let write = |name: &str, parts: &[(&str, &str)]| {
            let path = directory.path().join(name);
            let mut writer = zip::ZipWriter::new(fs::File::create(&path).unwrap());
            for (part, data) in parts {
                writer
                    .start_file(*part, zip::write::SimpleFileOptions::default())
                    .unwrap();
                writer.write_all(data.as_bytes()).unwrap();
            }
            writer.finish().unwrap();
            path
        };
        let other = write(
            "other",
            &[(
                "content.xml",
                "<?xml version=\"1.0\"?><data><topic/></data>",
            )],
        );
        assert_ne!(SourceFormat::detect(&other).ok(), Some(SourceFormat::Xmind));
        let odf_without_mimetype = write(
            "odf",
            &[(
                "content.xml",
                "<office:document-content xmlns:office=\"urn:oasis:names:tc:opendocument:xmlns:office:1.0\"/>",
            )],
        );
        assert_ne!(
            SourceFormat::detect(&odf_without_mimetype).ok(),
            Some(SourceFormat::Xmind)
        );
        let xmind = write(
            "map",
            &[(
                "content.xml",
                "<xmap-content xmlns=\"urn:xmind:xmap:xmlns:content:2.0\"><sheet/></xmap-content>",
            )],
        );
        assert_eq!(SourceFormat::detect(&xmind).unwrap(), SourceFormat::Xmind);
    }

    fn formats_in(sniffers: &[PrefixSniffer]) -> Vec<SourceFormat> {
        sniffers.iter().map(|&(_, format)| format).collect()
    }

    /// Detects `content` written once with `extension` and once without
    /// one, and returns both formats.
    fn detect_with_and_without(extension: &str, content: &str) -> (SourceFormat, SourceFormat) {
        let directory = tempfile::tempdir().unwrap();
        let named = directory.path().join(format!("input.{extension}"));
        let bare = directory.path().join("input");
        fs::write(&named, content).unwrap();
        fs::write(&bare, content).unwrap();
        (
            SourceFormat::detect(&named).unwrap(),
            SourceFormat::detect(&bare).unwrap(),
        )
    }

    #[test]
    fn json_and_yaml_file_tables_keep_their_order() {
        use SourceFormat::*;

        assert_eq!(
            formats_in(JSON_FILE_SNIFFERS),
            [
                Postman,
                Kubernetes,
                Compose,
                Sarif,
                TerraformPlan,
                CycloneDx,
                Spdx,
                StixJson,
                TaxiiJson,
                JsonPatch,
                JsonFeed,
                Iiif,
                CslJson,
                CloudEvents,
                FhirJson,
                Avro,
                OtlpJson,
                OcelJson,
                JsonApi,
                OpenLabel,
                CityJson,
                Har,
                Openapi,
                Asyncapi,
                JsonSchema,
                TopoJson,
                GeoJsonSeq,
                JsonSeq,
                JsonLd,
                GeoJson,
            ]
        );
        assert_eq!(formats_in(JSON_DIAGRAM_SNIFFERS), [Chart, Excalidraw]);
        assert_eq!(
            formats_in(YAML_FILE_SNIFFERS),
            [
                Kubernetes,
                Compose,
                GithubActions,
                Openapi,
                Asyncapi,
                JsonSchema
            ]
        );

        // Both YAML lists name the same vocabularies in the same order.
        let by_content: Vec<SourceFormat> = YAML_DOCUMENT_SNIFFERS
            .iter()
            .map(|&(_, format)| format)
            .collect();
        assert_eq!(formats_in(YAML_FILE_SNIFFERS), by_content);

        // Both JSON paths try OpenAPI, then AsyncAPI, then JSON Schema.
        let api_order = |formats: Vec<SourceFormat>| -> Vec<SourceFormat> {
            formats
                .into_iter()
                .filter(|format| matches!(format, Openapi | Asyncapi | JsonSchema))
                .collect()
        };
        let by_content: Vec<SourceFormat> = DATA_DOCUMENT_SNIFFERS
            .iter()
            .map(|&(_, format)| format)
            .collect();
        assert_eq!(
            api_order(formats_in(JSON_FILE_SNIFFERS)),
            [Openapi, Asyncapi, JsonSchema]
        );
        assert_eq!(api_order(by_content), [Openapi, Asyncapi, JsonSchema]);
    }

    #[test]
    fn json_and_yaml_tables_decide_which_overlapping_vocabulary_wins() {
        // A chart that also carries Excalidraw-like keys is a chart, with
        // the `.json` extension and without one.
        let chart = r#"{"type":"bar","labels":["a"],"series":[1],"elements":[],"appState":{}}"#;
        assert!(looks_like_chart_json(chart.as_bytes()));
        assert!(looks_like_excalidraw_json(chart.as_bytes()));
        assert_eq!(
            detect_with_and_without("json", chart),
            (SourceFormat::Chart, SourceFormat::Chart)
        );

        // TopoJSON is tried before GeoJSON.
        let topology =
            r#"{"type":"Topology","objects":{"a":{"type":"Point","coordinates":[0,0]}},"arcs":[]}"#;
        assert!(crate::geospatial::topojson::looks_like_topojson_prefix(
            topology.as_bytes()
        ));
        assert!(looks_like_geojson(topology.as_bytes()));
        assert_eq!(
            sniff_prefix(JSON_FILE_SNIFFERS, topology.as_bytes()),
            Some(SourceFormat::TopoJson)
        );

        // GeoJSON with a JSON-LD context is JSON-LD: plain GeoJSON is last.
        let linked = r#"{"@context":{"geojson":"https://purl.org/geojson/vocab#"},"@id":"x","type":"FeatureCollection","features":[]}"#;
        assert!(crate::document::jsonld::looks_like_prefix(
            linked.as_bytes()
        ));
        assert!(looks_like_geojson(linked.as_bytes()));
        assert_eq!(
            detect_with_and_without("json", linked),
            (SourceFormat::JsonLd, SourceFormat::JsonLd)
        );

        // A `.json` JSON Feed that also has a JSON-LD context stays a feed.
        let feed = r#"{"version":"https://jsonfeed.org/version/1.1","title":"t","@context":"https://schema.org","@id":"x","items":[]}"#;
        assert!(crate::document::jsonfeed::looks_like_prefix(
            feed.as_bytes()
        ));
        assert!(crate::document::jsonld::looks_like_prefix(feed.as_bytes()));
        assert_eq!(
            sniff_prefix(JSON_FILE_SNIFFERS, feed.as_bytes()),
            Some(SourceFormat::JsonFeed)
        );

        // YAML that declares both AsyncAPI and a JSON Schema dialect is
        // AsyncAPI either way.
        let asyncapi = "asyncapi: 2.6.0\n$schema: https://json-schema.org/draft/2020-12/schema\n";
        assert_eq!(
            detect_with_and_without("yaml", asyncapi),
            (SourceFormat::Asyncapi, SourceFormat::Asyncapi)
        );

        // YAML that declares both OpenAPI and a JSON Schema dialect is
        // OpenAPI either way: the root `openapi` key says what it is.
        let openapi = "openapi: 3.1.0\n$schema: https://json-schema.org/draft/2020-12/schema\n";
        assert!(!crate::document::jsonschema::looks_like_yaml_prefix(
            openapi.as_bytes()
        ));
        assert_eq!(
            detect_with_and_without("yaml", openapi),
            (SourceFormat::Openapi, SourceFormat::Openapi)
        );
    }

    #[test]
    fn openapi_json_with_schema_hints_is_openapi_not_json_schema() {
        // `info.title` and a component schema's `properties` (and, in 3.1, a
        // `$schema` dialect) all fit the JSON Schema hints; the root
        // `openapi` or `swagger` key is what decides.
        let cases = [
            r#"{
  "openapi": "3.0.3",
  "info": {"title": "Pets", "version": "1"},
  "paths": {},
  "components": {"schemas": {"Pet": {"type": "object", "properties": {"name": {"type": "string"}}}}}
}"#,
            r#"{
  "info": {"title": "Pets", "version": "1"},
  "components": {"schemas": {"Pet": {"$schema": "https://json-schema.org/draft/2020-12/schema", "properties": {}}}},
  "openapi": "3.1.0",
  "paths": {}
}"#,
            r#"{"swagger":"2.0","info":{"title":"Pets","version":"1"},"paths":{},"definitions":{"Pet":{"properties":{"id":{"type":"integer"}}}}}"#,
        ];
        for source in cases {
            assert!(
                !crate::document::jsonschema::looks_like_json_prefix(source.as_bytes()),
                "{source}"
            );
            assert_eq!(
                detect_with_and_without("json", source),
                (SourceFormat::Openapi, SourceFormat::Openapi),
                "{source}"
            );
        }

        // An AsyncAPI document with the same hints is AsyncAPI.
        let asyncapi = r#"{"asyncapi":"2.6.0","info":{"title":"Events","version":"1"},"channels":{},"components":{"schemas":{"User":{"properties":{}}}}}"#;
        assert_eq!(
            detect_with_and_without("json", asyncapi),
            (SourceFormat::Asyncapi, SourceFormat::Asyncapi)
        );

        // A schema that only describes an `openapi` property is still a
        // schema: the key is not on the root object.
        let schema =
            r#"{"title":"Config","type":"object","properties":{"openapi":{"type":"string"}}}"#;
        assert_eq!(
            detect_with_and_without("json", schema),
            (SourceFormat::JsonSchema, SourceFormat::JsonSchema)
        );
    }

    #[test]
    fn nested_services_and_kubernetes_lists_are_detected_by_their_root_keys() {
        // `services` inside another object (here a visual spec's data
        // block) does not make a Compose file, with or without `.json`.
        let spec = r#"{"version":"1.0","elements":[{"id":"logo","type":"image"}],"data":{"services":[{"name":"web"}]}}"#;
        assert_eq!(
            detect_with_and_without("json", spec),
            (SourceFormat::Json, SourceFormat::Json)
        );
        let compose = r#"{"name":"demo","services":{"web":{"image":"nginx"}}}"#;
        assert_eq!(
            detect_with_and_without("json", compose),
            (SourceFormat::Compose, SourceFormat::Compose)
        );

        // A Kubernetes `v1.List` has no root `metadata`; it is Kubernetes
        // with and without `.json`. Objects named only inside a value are not.
        let list = r#"{"apiVersion":"v1","kind":"List","items":[{"apiVersion":"v1","kind":"ConfigMap","metadata":{"name":"a"}}]}"#;
        assert_eq!(
            detect_with_and_without("json", list),
            (SourceFormat::Kubernetes, SourceFormat::Kubernetes)
        );
        let wrapped =
            r#"{"objects":[{"apiVersion":"v1","kind":"ConfigMap","metadata":{"name":"a"}}]}"#;
        assert_eq!(
            detect_with_and_without("json", wrapped),
            (SourceFormat::Json, SourceFormat::Json)
        );
    }

    #[test]
    fn json_record_descriptors_keep_their_names_order_and_file_names() {
        use SourceFormat::*;

        let names: Vec<(SourceFormat, &str)> = JSON_RECORD_FORMATS
            .iter()
            .map(|spec| (spec.format, spec.name))
            .collect();
        assert_eq!(
            names,
            [
                (CslJson, "CSL-JSON"),
                (JsonPatch, "JSONPATCH"),
                (JsonMergePatch, "JSONMERGEPATCH"),
                (JsonFeed, "JSONFEED"),
                (Iiif, "IIIF"),
                (CloudEvents, "CLOUDEVENTS"),
                (FhirJson, "FHIR-JSON"),
                (Avro, "AVRO"),
                (OtlpJson, "OTLP-JSON"),
                (OcelJson, "OCEL-JSON"),
                (JsonApi, "JSON-API"),
            ]
        );

        let directory = tempfile::tempdir().unwrap();
        let mut seen = Vec::new();
        for (index, spec) in FORMAT_FAMILIES
            .iter()
            .flat_map(|family| family.iter())
            .enumerate()
        {
            assert!(
                !seen.contains(&spec.format),
                "{:?} is described twice",
                spec.format
            );
            seen.push(spec.format);
            assert_eq!(spec.format.to_string(), spec.name);
            assert_eq!(
                format_spec(spec.format).map(|found| found.name),
                Some(spec.name)
            );

            for file_name in spec.file_names {
                assert_eq!(file_name.to_ascii_lowercase(), *file_name);
                let named = directory.path().join(file_name);
                fs::write(&named, b"{}").unwrap();
                assert_eq!(
                    SourceFormat::detect(&named).unwrap(),
                    spec.format,
                    "{file_name}"
                );
            }
            for suffix in spec.suffixes {
                assert_eq!(suffix.to_ascii_lowercase(), *suffix);
                let named = directory.path().join(format!("input{index}{suffix}"));
                fs::write(&named, b"{}").unwrap();
                assert_eq!(
                    SourceFormat::detect(&named).unwrap(),
                    spec.format,
                    "{suffix}"
                );
            }
            for extension in spec.extensions {
                assert_eq!(extension.to_ascii_lowercase(), *extension);
                let named = directory.path().join(format!("input{index}.{extension}"));
                fs::write(&named, b"{}").unwrap();
                assert_eq!(
                    SourceFormat::detect(&named).unwrap(),
                    spec.format,
                    "{extension}"
                );
            }
        }
    }

    #[test]
    fn no_ending_is_hidden_by_an_earlier_descriptor_of_its_family() {
        // Endings are tried descriptor by descriptor; an ending that ends
        // with an earlier descriptor's ending could never select its format.
        for family in FORMAT_FAMILIES {
            for (index, spec) in family.iter().enumerate() {
                for earlier in &family[..index] {
                    for name in spec.suffixes.iter().chain(spec.file_names) {
                        assert!(
                            !earlier.file_names.contains(name)
                                && !earlier.suffixes.iter().any(|other| name.ends_with(other)),
                            "{name} of {:?} is taken by {:?}",
                            spec.format,
                            earlier.format
                        );
                    }
                }
            }
        }
    }

    /// The list the plugin registry checks an extension against must name
    /// every extension that an arm of the `match` in `detect` decides.
    #[test]
    fn hand_written_extension_list_matches_the_arms_of_detect() {
        let source = include_str!("convert.rs");
        let start = source
            .find("            match ext.as_str() {")
            .expect("the extension match of detect");
        let end = start
            + source[start..]
                .find("                _ => {")
                .expect("the fallback arm of the extension match");
        let mut arms = Vec::new();
        for line in source[start..end].lines() {
            let Some(rest) = line.strip_prefix("                \"") else {
                continue;
            };
            let pattern = rest
                .split(" =>")
                .next()
                .unwrap()
                .split(" if ")
                .next()
                .unwrap();
            for name in pattern.split('|') {
                arms.push(name.trim().trim_matches('"').to_owned());
            }
        }
        arms.sort();
        let mut listed: Vec<String> = HAND_WRITTEN_EXTENSIONS
            .iter()
            .map(|name| (*name).to_owned())
            .collect();
        listed.sort();
        assert_eq!(arms, listed);
    }

    #[test]
    fn every_source_format_has_exactly_one_descriptor() {
        // The `Display` implementation and the converter dispatch look every
        // format up in the descriptors, so a variant without one would have
        // no name and no converter. The variants are read from this file,
        // because the enum cannot list itself.
        let source = include_str!("convert.rs");
        let start = source
            .find("pub enum SourceFormat {")
            .expect("the SourceFormat enum");
        let body = &source[start..];
        let body = &body[..body.find("\n}\n").expect("the end of the enum")];
        let mut variants: Vec<&str> = body
            .lines()
            .skip(1)
            .map(str::trim)
            .filter(|line| !line.starts_with("#[") && !line.starts_with("//"))
            .filter_map(|line| line.strip_suffix(','))
            .collect();
        assert!(
            variants
                .iter()
                .all(|name| !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric())),
            "{variants:?}"
        );
        assert_eq!(variants.len(), 298);

        let mut described: Vec<String> = FORMAT_FAMILIES
            .iter()
            .flat_map(|family| family.iter())
            .map(|spec| format!("{:?}", spec.format))
            .collect();
        variants.sort_unstable();
        described.sort_unstable();
        assert_eq!(described, variants);

        // Each one is named and found again by its own descriptor.
        for spec in FORMAT_FAMILIES.iter().flat_map(|family| family.iter()) {
            assert!(!spec.name.is_empty(), "{:?}", spec.format);
            assert_eq!(spec.format.to_string(), spec.name);
            assert_eq!(
                format_spec(spec.format).map(|found| found.name),
                Some(spec.name)
            );
        }
    }

    #[test]
    fn library_record_descriptors_keep_their_names_order_and_file_names() {
        use SourceFormat::*;

        let table: Vec<(SourceFormat, &str, &[&str], &[&str])> = LIBRARY_RECORD_FORMATS
            .iter()
            .map(|spec| (spec.format, spec.name, spec.suffixes, spec.extensions))
            .collect();
        let expected: [(SourceFormat, &str, &[&str], &[&str]); 5] = [
            (Alto, "ALTO", &[".alto", ".alto.xml"], &["alto"]),
            (Mets, "METS", &[".mets", ".mets.xml"], &["mets"]),
            (Marcxml, "MARCXML", &[".marcxml", ".marc.xml"], &["marcxml"]),
            (Mods, "MODS", &[".mods", ".mods.xml"], &["mods"]),
            (Marc, "MARC21", &[".marc", ".iso2709"], &["marc", "iso2709"]),
        ];
        assert_eq!(table, expected);

        // Every extension is also an ending, so the endings decide first.
        for spec in LIBRARY_RECORD_FORMATS {
            for extension in spec.extensions {
                let ending = format!(".{extension}");
                assert!(spec.suffixes.contains(&ending.as_str()), "{ending}");
            }
        }

        // The family keeps its place among the file-name checks: earlier
        // names still win, and its endings still win over later checks and
        // over the content.
        let directory = tempfile::tempdir().unwrap();
        let cases: [(&str, &[u8], SourceFormat); 9] = [
            ("test-page.alto.xml", b"<alto/>", Junit),
            ("report.junit.xml", b"<alto/>", Junit),
            ("page.ALTO.XML", b"{}", Alto),
            ("record.marc.xml", b"<mods/>", Marcxml),
            ("record.MODS", b"<alto/>", Mods),
            ("record.iso2709", b"", Marc),
            ("record.marc.json", b"{}", Json),
            ("city.citygml", b"", CityGml),
            ("module.dmodule.xml", b"", S1000d),
        ];
        for (name, body, format) in cases {
            let path = directory.path().join(name);
            fs::write(&path, body).unwrap();
            assert_eq!(SourceFormat::detect(&path).unwrap(), format, "{name}");
        }
    }

    #[test]
    fn asam_openx_descriptors_keep_their_names_order_and_file_names() {
        use SourceFormat::*;

        let table: Vec<(SourceFormat, &str, &[&str], &[&str])> = ASAM_OPENX_FORMATS
            .iter()
            .map(|spec| (spec.format, spec.name, spec.suffixes, spec.extensions))
            .collect();
        let expected: [(SourceFormat, &str, &[&str], &[&str]); 4] = [
            (
                OpenDrive,
                "OPENDRIVE",
                &[".opendrive.xml", ".open-drive.xml"],
                &["xodr", "opendrive"],
            ),
            (
                OpenCrg,
                "OPENCRG",
                &[".crg", ".opencrg"],
                &["crg", "opencrg"],
            ),
            (
                OpenScenario,
                "OPENSCENARIO",
                &[".openscenario.xml", ".open-scenario.xml"],
                &["xosc", "openscenario"],
            ),
            (
                OpenLabel,
                "OPENLABEL",
                &[".openlabel.json", ".openlabel", ".open-label.json"],
                &["openlabel"],
            ),
        ];
        assert_eq!(table, expected);

        // No other descriptor claims these extensions, so looking them up
        // after the remaining extension arms gives the same format.
        for spec in ASAM_OPENX_FORMATS {
            for extension in spec.extensions {
                assert_eq!(format_of_extension(extension), Some(spec.format));
            }
        }

        // The family keeps its place among the file-name checks: earlier
        // names still win, its endings still win over later checks and over
        // the content, and the extensions decide only after every ending.
        let directory = tempfile::tempdir().unwrap();
        let opendrive = b"<?xml version=\"1.0\"?><OpenDRIVE><header/></OpenDRIVE>";
        let cases: [(&str, &[u8], SourceFormat); 14] = [
            ("test-road.opendrive.xml", b"", Junit),
            ("feed.taxii.openlabel", b"{}", OpenLabel),
            ("labels.openlabel.taxii", b"{}", TaxiiJson),
            ("road.OPENDRIVE.XML", b"{}", OpenDrive),
            ("road.open-drive.xml", b"", OpenDrive),
            ("road.xodr", b"", OpenDrive),
            ("road.XOSC", opendrive, OpenScenario),
            ("road.opendrive.crg", opendrive, OpenCrg),
            ("scene.openscenario.xml", opendrive, OpenScenario),
            ("scene.open-label.json", b"", OpenLabel),
            ("scene.xosc.wsdl", b"", Wsdl),
            ("scene.openlabel.wsdl", b"", Wsdl),
            ("road.xodr.json", b"{}", Json),
            ("road.opendrive.xml.wsdl", b"", Wsdl),
        ];
        for (name, body, format) in cases {
            let path = directory.path().join(name);
            fs::write(&path, body).unwrap();
            assert_eq!(SourceFormat::detect(&path).unwrap(), format, "{name}");
        }
    }

    #[test]
    fn archival_description_descriptors_keep_their_names_order_and_file_names() {
        use SourceFormat::*;

        let table: Vec<(SourceFormat, &str, &[&str], &[&str])> = ARCHIVAL_DESCRIPTION_FORMATS
            .iter()
            .map(|spec| (spec.format, spec.name, spec.suffixes, spec.extensions))
            .collect();
        let expected: [(SourceFormat, &str, &[&str], &[&str]); 5] = [
            (Premis, "PREMIS", &[".premis", ".premis.xml"], &["premis"]),
            (Tei, "TEI", &[".tei", ".tei.xml"], &["tei"]),
            (Ead, "EAD", &[".ead", ".ead.xml"], &["ead"]),
            (
                EacCpf,
                "EAC-CPF",
                &[".eac-cpf", ".eac-cpf.xml", ".eac"],
                &["eac", "eac-cpf"],
            ),
            (
                DublinCore,
                "DUBLIN-CORE",
                &[".dublin-core.xml", ".dublin.xml", ".dc.xml"],
                &["dc", "dublin", "dublincore"],
            ),
        ];
        assert_eq!(table, expected);

        // No other descriptor claims these extensions, so looking them up
        // after the remaining extension arms gives the same format.
        for spec in ARCHIVAL_DESCRIPTION_FORMATS {
            for extension in spec.extensions {
                assert_eq!(format_of_extension(extension), Some(spec.format));
            }
        }

        // The family keeps its place among the file-name checks: earlier
        // names still win, its endings still win over later checks and over
        // the content, and the extensions decide only after every ending.
        let directory = tempfile::tempdir().unwrap();
        let tei = b"<?xml version=\"1.0\"?><TEI xmlns=\"http://www.tei-c.org/ns/1.0\"/>";
        let cases: [(&str, &[u8], SourceFormat); 14] = [
            ("test-doc.tei.xml", tei, Junit),
            ("doc.tei.plist", tei, Plist),
            ("doc.plist.tei", b"", Tei),
            ("DOC.TEI.XML", b"{}", Tei),
            ("doc.ead.xml", tei, Ead),
            ("doc.eac", b"", EacCpf),
            ("doc.eac-cpf.xml", tei, EacCpf),
            ("doc.premis.xml", tei, Premis),
            ("doc.dc", b"", DublinCore),
            ("doc.DUBLINCORE", tei, DublinCore),
            ("doc.gmd.xml.dc.xml", b"", DublinCore),
            ("doc.premis.gmd.xml", b"", Iso19115),
            ("doc.tei.json", b"{}", Json),
            ("doc.dc.json", b"{}", Json),
        ];
        for (name, body, format) in cases {
            let path = directory.path().join(name);
            fs::write(&path, body).unwrap();
            assert_eq!(SourceFormat::detect(&path).unwrap(), format, "{name}");
        }
    }

    #[test]
    fn xml_tooling_descriptors_keep_their_names_order_and_file_names() {
        use SourceFormat::*;

        let table: Vec<(SourceFormat, &str, &[&str], &[&str])> = XML_TOOLING_FORMATS
            .iter()
            .map(|spec| (spec.format, spec.name, spec.suffixes, spec.extensions))
            .collect();
        let expected: [(SourceFormat, &str, &[&str], &[&str]); 4] = [
            (Xsd, "XSD", &[".xsd", ".xsd.xml", ".schema.xsd"], &[]),
            (Xslt, "XSLT", &[".xsl", ".xslt", ".xsl.xml"], &[]),
            (
                XslFo,
                "XSL-FO",
                &[".fo", ".xslfo", ".xsl-fo.xml", ".fo.xml"],
                &[],
            ),
            (Xproc, "XPROC", &[".xpl", ".xproc", ".xproc.xml"], &[]),
        ];
        assert_eq!(table, expected);

        // The family keeps its place among the file-name checks: earlier
        // names still win, its endings still win over later checks (the
        // JUnit names among them) and over the content, and names that only
        // contain one of its endings go on to the later checks.
        let directory = tempfile::tempdir().unwrap();
        let xslt = b"<?xml version=\"1.0\"?><xsl:stylesheet version=\"1.0\" \
            xmlns:xsl=\"http://www.w3.org/1999/XSL/Transform\"/>";
        let cases: [(&str, &[u8], SourceFormat); 16] = [
            ("doc.xsd.biopax", xslt, Biopax),
            ("doc.biopax.xsd", b"", Xsd),
            ("test-doc.xsd.xml", xslt, Xsd),
            ("test-doc.xml", xslt, Junit),
            ("DOC.XSD", b"{}", Xsd),
            ("doc.schema.xsd", xslt, Xsd),
            ("doc.xsd.xml", xslt, Xsd),
            ("doc.xsl.xml", b"", Xslt),
            ("doc.xslt", b"{}", Xslt),
            ("doc.fo.xml", xslt, XslFo),
            ("doc.xsl-fo.xml", b"", XslFo),
            ("doc.xproc.xml", xslt, Xproc),
            ("doc.wadl.xsd", b"", Xsd),
            ("doc.xsd.wadl", b"", Wadl),
            ("doc.fo.policy.xml", b"", Xacml),
            ("doc.xsd.json", b"{}", Json),
        ];
        for (name, body, format) in cases {
            let path = directory.path().join(name);
            fs::write(&path, body).unwrap();
            assert_eq!(SourceFormat::detect(&path).unwrap(), format, "{name}");
        }
    }

    #[test]
    fn web_service_descriptors_keep_their_names_order_and_file_names() {
        use SourceFormat::*;

        let table: Vec<(SourceFormat, &str, &[&str], &[&str])> = WEB_SERVICE_FORMATS
            .iter()
            .map(|spec| (spec.format, spec.name, spec.suffixes, spec.extensions))
            .collect();
        let expected: [(SourceFormat, &str, &[&str], &[&str]); 4] = [
            (Wadl, "WADL", &[".wadl", ".wadl.xml"], &[]),
            (
                OpenSearch,
                "OPENSEARCH",
                &[".osdd", ".opensearch", ".opensearchdescription.xml"],
                &[],
            ),
            (
                Saml,
                "SAML",
                &[".saml", ".saml.xml", ".saml-metadata.xml"],
                &[],
            ),
            (
                Xacml,
                "XACML",
                &[".xacml", ".xacml.xml", ".policy.xml"],
                &[],
            ),
        ];
        assert_eq!(table, expected);

        // The family keeps its place among the file-name checks: the XML
        // tooling names before it still win, its endings still win over
        // later checks (the JUnit and coverage names among them) and over
        // the content, and names that only contain one of its endings go on
        // to the later checks.
        let directory = tempfile::tempdir().unwrap();
        let wadl = b"<?xml version=\"1.0\"?>\
            <application xmlns=\"http://wadl.dev.java.net/2009/02\"/>";
        let cases: [(&str, &[u8], SourceFormat); 17] = [
            ("doc.wadl.xsd", wadl, Xsd),
            ("doc.xsd.wadl", b"", Wadl),
            ("doc.wadl.biopax", wadl, Biopax),
            ("DOC.WADL", b"{}", Wadl),
            ("doc.wadl.xml", b"", Wadl),
            ("doc.osdd", wadl, OpenSearch),
            ("doc.opensearchdescription.xml", wadl, OpenSearch),
            ("doc.saml.xml", wadl, Saml),
            ("doc.saml-metadata.xml", b"", Saml),
            ("doc.wadl.saml", b"", Saml),
            ("doc.saml.xacml", b"", Xacml),
            ("doc.policy.xml", wadl, Xacml),
            ("test-doc.policy.xml", wadl, Xacml),
            ("test-doc.xml", wadl, Junit),
            ("doc.jacoco.saml.xml", b"", Saml),
            ("doc.saml.jacoco.xml", b"", Coverage),
            ("doc.xacml.json", b"{}", Json),
        ];
        for (name, body, format) in cases {
            let path = directory.path().join(name);
            fs::write(&path, body).unwrap();
            assert_eq!(SourceFormat::detect(&path).unwrap(), format, "{name}");
        }
    }

    /// The file-name checks that opened [`SourceFormat::detect`] before any
    /// of them moved into a descriptor, in the order they were written: the
    /// first entry with an ending the name ends with was the format.
    const LEADING_FILE_NAME_CHECKS: &[(SourceFormat, &[&str])] = &[
        (SourceFormat::Xjdf, &[".xjdf"]),
        (SourceFormat::Idml, &[".idml"]),
        (SourceFormat::Tmx, &[".tmx", ".tmx.xml"]),
        (SourceFormat::Tbx, &[".tbx", ".tbx.xml"]),
        (SourceFormat::GbXml, &[".gbxml", ".gbxml.xml"]),
        (SourceFormat::FhirXml, &[".fhir.xml", ".fhirxml"]),
        (SourceFormat::OaiPmh, &[".oaipmh", ".oai-pmh", ".oai.xml"]),
        (SourceFormat::Onix, &[".onix", ".onix.xml", ".onix3"]),
        (SourceFormat::Xpdl, &[".xpdl", ".xpdl.xml"]),
        (SourceFormat::Cda, &[".cda", ".cda.xml", ".ccd.xml"]),
        (
            SourceFormat::Iso20022,
            &[".iso20022.xml", ".pain.xml", ".pacs.xml", ".camt.xml"],
        ),
        (SourceFormat::Sbml, &[".sbml", ".sbml.xml"]),
        (SourceFormat::Cellml, &[".cellml", ".cellml.xml"]),
        (SourceFormat::OcelXml, &[".xmlocel", ".ocel.xml"]),
        (SourceFormat::EnergyPlusIdf, &[".idf", ".energyplus.idf"]),
        (SourceFormat::EnergyPlusEpw, &[".epw", ".energyplus.epw"]),
        (
            SourceFormat::Rinex,
            &[".rnx", ".rinex", ".obs", ".nav", ".gnav"],
        ),
        (SourceFormat::Sat, &[".sat"]),
        (
            SourceFormat::Sedml,
            &[".sedml", ".sedml.xml", ".sed-ml.xml"],
        ),
        (SourceFormat::Sbgnml, &[".sbgn", ".sbgnml", ".sbgn.xml"]),
        (SourceFormat::Omex, &[".omex", ".omex.zip", ".combine"]),
        (SourceFormat::Xdmf, &[".xdmf", ".xmf"]),
        (SourceFormat::Pvd, &[".pvd"]),
        (SourceFormat::Fds, &[".fds"]),
        (SourceFormat::Abiword, &[".abw"]),
        (SourceFormat::Neuroml, &[".nml", ".neuroml", ".neuroml.xml"]),
        (SourceFormat::Biopax, &[".biopax", ".biopax.xml"]),
    ];

    /// The format the checks in [`LEADING_FILE_NAME_CHECKS`] gave `name`.
    fn leading_file_name_format(name: &str) -> Option<SourceFormat> {
        let name = name.to_ascii_lowercase();
        LEADING_FILE_NAME_CHECKS
            .iter()
            .find(|(_, endings)| endings.iter().any(|ending| name.ends_with(ending)))
            .map(|(format, _)| *format)
    }

    /// Checks that the converter dispatch gives `fixture`, a file in
    /// `tests/fixtures`, the pages and warnings that `direct`, the converter
    /// its arm used to call, gives it.
    fn assert_dispatch_matches_converter(fixture: &str, format: SourceFormat, direct: ConvertFn) {
        let input = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures")
            .join(fixture);
        assert_dispatch_matches_converter_at(&input, format, direct);
    }

    /// Checks that the converter dispatch gives the file at `input` the
    /// pages and warnings that `direct` gives it.
    fn assert_dispatch_matches_converter_at(input: &Path, format: SourceFormat, direct: ConvertFn) {
        let fixture = input.display();
        let options = ConvertOptions::default();

        let mut expected_pages = Vec::new();
        let mut expected_sink = FnPageConsumer(|page: Page| {
            expected_pages.push(page);
            Ok(())
        });
        let expected_warnings = direct(input, &options, &mut expected_sink).unwrap();

        let mut pages = Vec::new();
        let mut sink = FnPageConsumer(|page: Page| {
            pages.push(page);
            Ok(())
        });
        let (detected, _, warnings) = convert_path_with(input, &options, &mut sink).unwrap();

        assert_eq!(detected, format, "{fixture}");
        assert!(!pages.is_empty(), "{fixture}");
        assert_eq!(pages, expected_pages, "{fixture}");
        assert_eq!(warnings, expected_warnings, "{fixture}");
    }

    #[test]
    fn systems_biology_descriptors_keep_their_names_order_and_file_names() {
        use SourceFormat::*;

        let table: Vec<(SourceFormat, &str, &[&str], &[&str])> = SYSTEMS_BIOLOGY_FORMATS
            .iter()
            .map(|spec| (spec.format, spec.name, spec.suffixes, spec.extensions))
            .collect();
        let expected: [(SourceFormat, &str, &[&str], &[&str]); 7] = [
            (Sbml, "SBML", &[".sbml", ".sbml.xml"], &[]),
            (Cellml, "CELLML", &[".cellml", ".cellml.xml"], &[]),
            (
                Sedml,
                "SEDML",
                &[".sedml", ".sedml.xml", ".sed-ml.xml"],
                &[],
            ),
            (Sbgnml, "SBGNML", &[".sbgn", ".sbgnml", ".sbgn.xml"], &[]),
            (Omex, "OMEX", &[".omex", ".omex.zip", ".combine"], &[]),
            (
                Neuroml,
                "NEUROML",
                &[".nml", ".neuroml", ".neuroml.xml"],
                &[],
            ),
            (Biopax, "BIOPAX", &[".biopax", ".biopax.xml"], &[]),
        ];
        assert_eq!(table, expected);

        // The family keeps its place among the file-name checks: its endings
        // still win over later checks (the XML tooling, JUnit and coverage
        // names among them) and over the content, and names that only
        // contain one of its endings go on to the later checks.
        let directory = tempfile::tempdir().unwrap();
        let sbml = b"<?xml version=\"1.0\"?>\
            <sbml xmlns=\"http://www.sbml.org/sbml/level3/version2/core\"/>";
        let cases: [(&str, &[u8], SourceFormat); 16] = [
            ("MODEL.SBML", b"{}", Sbml),
            ("model.sbml.xml", b"", Sbml),
            ("model.cellml.xml", sbml, Cellml),
            ("run.sed-ml.xml", sbml, Sedml),
            ("map.sbgn", sbml, Sbgnml),
            ("map.sbgn.xml", b"", Sbgnml),
            ("archive.omex.zip", b"", Omex),
            ("archive.combine", sbml, Omex),
            ("cell.nml", sbml, Neuroml),
            ("pathway.biopax.xml", sbml, Biopax),
            ("test-model.sbml.xml", sbml, Sbml),
            ("test-model.xml", sbml, Junit),
            ("model.sbml.xsd", sbml, Xsd),
            ("model.xsd.sbml", b"", Sbml),
            ("model.sbml.jacoco.xml", b"", Coverage),
            ("model.biopax.json", b"{}", Json),
        ];
        for (name, body, format) in cases {
            let path = directory.path().join(name);
            fs::write(&path, body).unwrap();
            assert_eq!(SourceFormat::detect(&path).unwrap(), format, "{name}");
        }
    }

    #[test]
    fn publishing_exchange_descriptors_keep_their_names_order_and_file_names() {
        use SourceFormat::*;

        let table: Vec<(SourceFormat, &str, &[&str], &[&str])> = PUBLISHING_EXCHANGE_FORMATS
            .iter()
            .map(|spec| (spec.format, spec.name, spec.suffixes, spec.extensions))
            .collect();
        let expected: [(SourceFormat, &str, &[&str], &[&str]); 6] = [
            (Xjdf, "XJDF", &[".xjdf"], &["xjdf"]),
            (Idml, "IDML", &[".idml"], &[]),
            (Tmx, "TMX", &[".tmx", ".tmx.xml"], &[]),
            (Tbx, "TBX", &[".tbx", ".tbx.xml"], &[]),
            (Onix, "ONIX", &[".onix", ".onix.xml", ".onix3"], &[]),
            (Abiword, "ABIWORD", &[".abw"], &[]),
        ];
        assert_eq!(table, expected);

        // The family keeps its place among the file-name checks: its endings
        // still win over later checks (the XML tooling, JUnit and coverage
        // names among them) and over the content, and names that only
        // contain one of its endings go on to the later checks.
        let directory = tempfile::tempdir().unwrap();
        let tmx = b"<?xml version=\"1.0\"?><tmx version=\"1.4\"><body/></tmx>";
        let cases: [(&str, &[u8], SourceFormat); 15] = [
            ("JOB.XJDF", b"{}", Xjdf),
            ("layout.idml", b"", Idml),
            ("memory.tmx", b"", Tmx),
            ("memory.tmx.xml", b"{}", Tmx),
            ("terms.tbx.xml", tmx, Tbx),
            ("books.onix", tmx, Onix),
            ("books.onix.xml", tmx, Onix),
            ("books.onix3", b"", Onix),
            ("letter.abw", tmx, Abiword),
            ("test-memory.tmx.xml", tmx, Tmx),
            ("test-memory.xml", tmx, Junit),
            ("memory.tmx.xsd", tmx, Xsd),
            ("memory.xsd.tmx", b"", Tmx),
            ("memory.tmx.jacoco.xml", b"", Coverage),
            ("memory.tbx.json", b"{}", Json),
        ];
        for (name, body, format) in cases {
            let path = directory.path().join(name);
            fs::write(&path, body).unwrap();
            assert_eq!(SourceFormat::detect(&path).unwrap(), format, "{name}");
        }
    }

    #[test]
    fn publishing_exchange_descriptors_convert_like_their_converters() {
        use SourceFormat::*;

        let cases: [(&str, SourceFormat, ConvertFn); 6] = [
            ("sample.xjdf", Xjdf, crate::document::jdf::convert_xjdf),
            ("sample.idml", Idml, crate::document::idml::convert),
            ("sample.tmx", Tmx, crate::document::tmx::convert),
            ("sample.tbx", Tbx, crate::document::tbx::convert),
            ("sample.onix", Onix, crate::document::onix::convert),
            ("sample.abw", Abiword, crate::document::abiword::convert),
        ];
        assert_eq!(cases.len(), PUBLISHING_EXCHANGE_FORMATS.len());
        for (fixture, format, direct) in cases {
            assert_dispatch_matches_converter(fixture, format, direct);
        }
    }

    #[test]
    fn exchange_record_descriptors_keep_their_names_order_and_file_names() {
        use SourceFormat::*;

        let table: Vec<(SourceFormat, &str, &[&str], &[&str])> = EXCHANGE_RECORD_FORMATS
            .iter()
            .map(|spec| (spec.format, spec.name, spec.suffixes, spec.extensions))
            .collect();
        let expected: [(SourceFormat, &str, &[&str], &[&str]); 6] = [
            (FhirXml, "FHIR-XML", &[".fhir.xml", ".fhirxml"], &[]),
            (OaiPmh, "OAIPMH", &[".oaipmh", ".oai-pmh", ".oai.xml"], &[]),
            (Xpdl, "XPDL", &[".xpdl", ".xpdl.xml"], &[]),
            (Cda, "CDA", &[".cda", ".cda.xml", ".ccd.xml"], &[]),
            (
                Iso20022,
                "ISO20022",
                &[".iso20022.xml", ".pain.xml", ".pacs.xml", ".camt.xml"],
                &[],
            ),
            (OcelXml, "OCEL-XML", &[".xmlocel", ".ocel.xml"], &[]),
        ];
        assert_eq!(table, expected);

        // The family keeps its place among the file-name checks: its endings
        // still win over later checks (the XML tooling, JUnit and coverage
        // names among them) and over the content, and names that only
        // contain one of its endings go on to the later checks.
        let directory = tempfile::tempdir().unwrap();
        let cda = b"<?xml version=\"1.0\"?><ClinicalDocument xmlns=\"urn:hl7-org:v3\"/>";
        let cases: [(&str, &[u8], SourceFormat); 18] = [
            ("PATIENT.FHIR.XML", b"{}", FhirXml),
            ("patient.fhirxml", cda, FhirXml),
            ("harvest.oaipmh", cda, OaiPmh),
            ("harvest.oai.xml", cda, OaiPmh),
            ("process.xpdl.xml", cda, Xpdl),
            ("summary.cda", b"", Cda),
            ("summary.ccd.xml", b"", Cda),
            ("payment.pain.xml", cda, Iso20022),
            ("statement.camt.xml", cda, Iso20022),
            ("log.xmlocel", cda, OcelXml),
            ("log.ocel.xml", cda, OcelXml),
            ("test-summary.cda.xml", cda, Cda),
            ("test-summary.xml", cda, Junit),
            ("summary.cda.xsd", cda, Xsd),
            ("summary.xsd.cda", b"", Cda),
            ("summary.cda.sbml", cda, Sbml),
            ("summary.cda.jacoco.xml", b"", Coverage),
            ("summary.cda.json", b"{}", Json),
        ];
        for (name, body, format) in cases {
            let path = directory.path().join(name);
            fs::write(&path, body).unwrap();
            assert_eq!(SourceFormat::detect(&path).unwrap(), format, "{name}");
        }
    }

    #[test]
    fn exchange_record_descriptors_convert_like_their_converters() {
        use SourceFormat::*;

        let cases: [(&str, SourceFormat, ConvertFn); 6] = [
            (
                "sample.fhir.xml",
                FhirXml,
                crate::document::fhir_xml::convert,
            ),
            ("sample.oaipmh", OaiPmh, crate::document::oaipmh::convert),
            ("sample.xpdl", Xpdl, crate::document::xpdl::convert),
            ("sample.cda", Cda, crate::document::cda::convert),
            (
                "sample.iso20022.xml",
                Iso20022,
                crate::document::iso20022::convert,
            ),
            (
                "sample.xmlocel",
                OcelXml,
                crate::document::ocel_xml::convert,
            ),
        ];
        assert_eq!(cases.len(), EXCHANGE_RECORD_FORMATS.len());
        for (fixture, format, direct) in cases {
            assert_dispatch_matches_converter(fixture, format, direct);
        }
    }

    #[test]
    fn engineering_data_descriptors_keep_their_names_order_and_file_names() {
        use SourceFormat::*;

        let table: Vec<(SourceFormat, &str, &[&str], &[&str])> = ENGINEERING_DATA_FORMATS
            .iter()
            .map(|spec| (spec.format, spec.name, spec.suffixes, spec.extensions))
            .collect();
        let expected: [(SourceFormat, &str, &[&str], &[&str]); 7] = [
            (GbXml, "GBXML", &[".gbxml", ".gbxml.xml"], &[]),
            (
                EnergyPlusIdf,
                "ENERGYPLUS-IDF",
                &[".idf", ".energyplus.idf"],
                &[],
            ),
            (
                EnergyPlusEpw,
                "ENERGYPLUS-EPW",
                &[".epw", ".energyplus.epw"],
                &[],
            ),
            (
                Rinex,
                "RINEX",
                &[".rnx", ".rinex", ".obs", ".nav", ".gnav"],
                &[],
            ),
            (Xdmf, "XDMF", &[".xdmf", ".xmf"], &[]),
            (Pvd, "PVD", &[".pvd"], &[]),
            (Fds, "FDS", &[".fds"], &[]),
        ];
        assert_eq!(table, expected);

        // The family keeps its place among the file-name checks: its endings
        // still win over later checks (the XML tooling, JUnit and coverage
        // names among them) and over the content, and names that only
        // contain one of its endings go on to the later checks.
        let directory = tempfile::tempdir().unwrap();
        let gbxml = b"<?xml version=\"1.0\"?><gbXML xmlns=\"http://www.gbxml.org/schema\"/>";
        let cases: [(&str, &[u8], SourceFormat); 20] = [
            ("BUILDING.GBXML", b"{}", GbXml),
            ("building.gbxml.xml", b"", GbXml),
            ("building.idf", gbxml, EnergyPlusIdf),
            ("building.energyplus.idf", b"", EnergyPlusIdf),
            ("weather.epw", gbxml, EnergyPlusEpw),
            ("station.rnx", gbxml, Rinex),
            ("station.obs", b"", Rinex),
            ("station.gnav", b"", Rinex),
            ("mesh.xdmf", gbxml, Xdmf),
            ("mesh.xmf", b"", Xdmf),
            ("series.pvd", gbxml, Pvd),
            ("room.fds", gbxml, Fds),
            ("test-building.gbxml.xml", gbxml, GbXml),
            ("test-building.xml", gbxml, Junit),
            ("building.gbxml.xsd", gbxml, Xsd),
            ("building.xsd.gbxml", b"", GbXml),
            ("building.gbxml.cda", gbxml, Cda),
            ("building.idf.sat", b"", Sat),
            ("building.gbxml.jacoco.xml", b"", Coverage),
            ("building.gbxml.json", b"{}", Json),
        ];
        for (name, body, format) in cases {
            let path = directory.path().join(name);
            fs::write(&path, body).unwrap();
            assert_eq!(SourceFormat::detect(&path).unwrap(), format, "{name}");
        }
    }

    #[test]
    fn engineering_data_descriptors_convert_like_their_converters() {
        use SourceFormat::*;

        let cases: [(&str, SourceFormat, ConvertFn); 7] = [
            ("sample.gbxml", GbXml, crate::document::gbxml::convert),
            (
                "sample.idf",
                EnergyPlusIdf,
                crate::document::energyplus::convert_idf,
            ),
            (
                "sample.epw",
                EnergyPlusEpw,
                crate::document::energyplus::convert_epw,
            ),
            ("sample.rnx", Rinex, crate::document::rinex::convert),
            ("sample.xdmf", Xdmf, crate::document::xdmf::convert),
            ("sample.pvd", Pvd, crate::document::pvd::convert),
            ("sample.fds", Fds, crate::document::fds::convert),
        ];
        assert_eq!(cases.len(), ENGINEERING_DATA_FORMATS.len());
        for (fixture, format, direct) in cases {
            assert_dispatch_matches_converter(fixture, format, direct);
        }
    }

    #[test]
    fn bioinformatics_descriptors_keep_their_names_order_and_file_names() {
        use SourceFormat::*;

        let table: Vec<(SourceFormat, &str, &[&str], &[&str])> = BIOINFORMATICS_FORMATS
            .iter()
            .map(|spec| (spec.format, spec.name, spec.suffixes, spec.extensions))
            .collect();
        let expected: [(SourceFormat, &str, &[&str], &[&str]); 11] = [
            (Fasta, "FASTA", &[], &["fa", "fasta", "fna", "faa"]),
            (Fastq, "FASTQ", &[], &["fq", "fastq"]),
            (Wig, "WIG", &[], &["wig", "wiggle"]),
            (Sam, "SAM", &[], &["sam"]),
            (Maf, "MAF", &[], &["maf"]),
            (Newick, "NEWICK", &[], &["nwk", "newick", "tree"]),
            (Stockholm, "STOCKHOLM", &[], &["sto", "stockholm"]),
            (Clustal, "CLUSTAL", &[], &["aln", "clustal", "clustalw"]),
            (Nexus, "NEXUS", &[], &["nex", "nexus"]),
            (Genbank, "GENBANK", &[], &["gb", "gbk", "genbank"]),
            (Embl, "EMBL", &[], &["embl", "emb"]),
        ];
        assert_eq!(table, expected);

        // An extension selects its format whatever the file holds, in any
        // letter case, and only once no file-name check has matched: a
        // later ending still wins, and an ending before the extension does
        // not.
        let directory = tempfile::tempdir().unwrap();
        let fasta = b">seq1\nACGT\n";
        let cases: [(&str, &[u8], SourceFormat); 16] = [
            ("READS.FASTA", b"{}", Fasta),
            ("reads.fna", b"", Fasta),
            ("reads.fq", fasta, Fastq),
            ("signal.wiggle", fasta, Wig),
            ("reads.sam", fasta, Sam),
            ("blocks.maf", fasta, Maf),
            ("species.tree", fasta, Newick),
            ("family.sto", fasta, Stockholm),
            ("family.clustalw", fasta, Clustal),
            ("trees.nex", fasta, Nexus),
            ("record.gbk", fasta, Genbank),
            ("record.emb", fasta, Embl),
            ("model.sbml.fasta", b"", Fasta),
            ("reads.fasta.sbml", fasta, Sbml),
            ("reads.fasta.xsd", fasta, Xsd),
            ("reads.fasta.json", b"{}", Json),
        ];
        for (name, body, format) in cases {
            let path = directory.path().join(name);
            fs::write(&path, body).unwrap();
            assert_eq!(SourceFormat::detect(&path).unwrap(), format, "{name}");
        }
    }

    #[test]
    fn bioinformatics_descriptors_convert_like_their_converters() {
        use SourceFormat::*;

        let cases: [(&str, SourceFormat, ConvertFn); 11] = [
            ("sample.fasta", Fasta, crate::document::fastx::convert_fasta),
            ("sample.fastq", Fastq, crate::document::fastx::convert_fastq),
            ("sample.wig", Wig, crate::document::wig::convert),
            ("sample.sam", Sam, crate::document::sam::convert),
            ("sample.maf", Maf, crate::document::maf::convert),
            ("sample.nwk", Newick, crate::document::newick::convert),
            ("sample.sto", Stockholm, crate::document::stockholm::convert),
            ("sample.aln", Clustal, crate::document::clustal::convert),
            ("sample.nex", Nexus, crate::document::nexus::convert),
            ("sample.gb", Genbank, crate::document::genbank::convert),
            ("sample.embl", Embl, crate::document::embl::convert),
        ];
        assert_eq!(cases.len(), BIOINFORMATICS_FORMATS.len());
        for (fixture, format, direct) in cases {
            assert_dispatch_matches_converter(fixture, format, direct);
        }
    }

    #[test]
    fn mail_and_calendar_descriptors_keep_their_names_order_and_file_names() {
        use SourceFormat::*;

        let table: Vec<(SourceFormat, &str, &[&str], &[&str])> = MAIL_AND_CALENDAR_FORMATS
            .iter()
            .map(|spec| (spec.format, spec.name, spec.suffixes, spec.extensions))
            .collect();
        let expected: [(SourceFormat, &str, &[&str], &[&str]); 3] = [
            (Msg, "MSG", &[], &["msg"]),
            (Ical, "ICAL", &[], &["ics"]),
            (Vcalendar, "VCALENDAR", &[], &["vcs"]),
        ];
        assert_eq!(table, expected);

        // An extension selects its format whatever the file holds, in any
        // letter case, and only once no file-name check has matched: a
        // later ending still wins, and an ending before the extension does
        // not.
        let directory = tempfile::tempdir().unwrap();
        let mail = b"From: a@example.test\r\nSubject: Hello\r\n\r\nBody\r\n";
        let cases: [(&str, &[u8], SourceFormat); 12] = [
            ("LETTER.EML", b"{}", Eml),
            ("letter.emlx", b"", Emlx),
            ("archive.mbox", mail, Mbox),
            ("page.mht", mail, Mhtml),
            ("page.mhtml", b"", Mhtml),
            ("letter.msg", mail, Msg),
            ("schedule.ics", mail, Ical),
            ("schedule.vcs", mail, Vcalendar),
            ("model.sbml.eml", b"", Eml),
            ("letter.eml.sbml", mail, Sbml),
            ("letter.eml.xsd", mail, Xsd),
            ("letter.eml.json", b"{}", Json),
        ];
        for (name, body, format) in cases {
            let path = directory.path().join(name);
            fs::write(&path, body).unwrap();
            assert_eq!(SourceFormat::detect(&path).unwrap(), format, "{name}");
        }
    }

    #[test]
    fn mail_and_calendar_descriptors_convert_like_their_converters() {
        use SourceFormat::*;

        let fixtures: [(&str, SourceFormat, ConvertFn); 2] = [
            ("outlook_message.msg", Msg, crate::document::msg::convert),
            (
                "meeting.vcs",
                Vcalendar,
                crate::document::ical::convert_vcalendar,
            ),
        ];
        for (fixture, format, direct) in fixtures {
            assert_dispatch_matches_converter(fixture, format, direct);
        }

        // The repository has no iCalendar fixture: write one.
        let directory = tempfile::tempdir().unwrap();
        let input = directory.path().join("schedule.ics");
        fs::write(
            &input,
            concat!(
                "BEGIN:VCALENDAR\r\nVERSION:2.0\r\n",
                "BEGIN:VEVENT\r\nUID:event-1\r\nDTSTAMP:20240912T120000Z\r\n",
                "DTSTART:20240913T100000Z\r\nDTEND:20240913T110000Z\r\n",
                "SUMMARY:Quarterly planning\r\nEND:VEVENT\r\n",
                "END:VCALENDAR\r\n",
            ),
        )
        .unwrap();
        assert_dispatch_matches_converter_at(&input, Ical, crate::document::ical::convert);
        assert_eq!(fixtures.len() + 1, MAIL_AND_CALENDAR_FORMATS.len());
    }

    #[test]
    fn geospatial_descriptors_keep_their_names_order_and_file_names() {
        use SourceFormat::*;

        let table: Vec<(SourceFormat, &str, &[&str], &[&str])> = GEOSPATIAL_FORMATS
            .iter()
            .map(|spec| (spec.format, spec.name, spec.suffixes, spec.extensions))
            .collect();
        let expected: [(SourceFormat, &str, &[&str], &[&str]); 8] = [
            (TopoJson, "TOPOJSON", &[], &["topojson"]),
            (Gpx, "GPX", &[], &["gpx"]),
            (Wkt, "WKT", &[], &["wkt", "ewkt"]),
            (Kml, "KML", &[], &["kml"]),
            (Kmz, "KMZ", &[], &["kmz"]),
            (Shapefile, "SHAPEFILE", &[], &["shp"]),
            (Dbf, "DBF", &[], &["dbf"]),
            (EsriAsciiGrid, "ESRI ASCII GRID", &[], &[]),
        ];
        assert_eq!(table, expected);

        // An extension selects its format whatever the file holds, in any
        // letter case, and only once no file-name check has matched: a
        // later ending still wins, and an ending before the extension does
        // not.
        let directory = tempfile::tempdir().unwrap();
        let wkt = b"POINT (1 2)\n";
        let cases: [(&str, &[u8], SourceFormat); 13] = [
            ("REGIONS.TOPOJSON", b"{}", TopoJson),
            ("features.gpkg", b"", Geopackage),
            ("track.gpx", wkt, Gpx),
            ("shape.wkt", b"{}", Wkt),
            ("shape.ewkt", wkt, Wkt),
            ("places.kml", wkt, Kml),
            ("places.kmz", wkt, Kmz),
            ("parcels.shp", wkt, Shapefile),
            ("parcels.dbf", wkt, Dbf),
            ("model.sbml.gpx", b"", Gpx),
            ("track.gpx.sbml", wkt, Sbml),
            ("track.gpx.xsd", wkt, Xsd),
            ("track.gpx.json", b"{}", Json),
        ];
        for (name, body, format) in cases {
            let path = directory.path().join(name);
            fs::write(&path, body).unwrap();
            assert_eq!(SourceFormat::detect(&path).unwrap(), format, "{name}");
        }
    }

    #[test]
    fn geospatial_descriptors_convert_like_their_converters() {
        use SourceFormat::*;

        let cases: [(&str, SourceFormat, ConvertFn); 8] = [
            (
                "sample.topojson",
                TopoJson,
                crate::geospatial::topojson::convert,
            ),
            ("sample.gpx", Gpx, crate::geospatial::gpx::convert),
            ("sample.wkt", Wkt, crate::geospatial::wkt::convert),
            ("sample.kml", Kml, crate::geospatial::kml::convert_kml),
            ("sample.kmz", Kmz, crate::geospatial::kml::convert_kmz),
            (
                "sample_polygon.shp",
                Shapefile,
                crate::geospatial::shapefile::convert,
            ),
            (
                "sample_attributes.dbf",
                Dbf,
                crate::geospatial::dbase::convert,
            ),
            (
                "sample_elevation.asc",
                EsriAsciiGrid,
                crate::geospatial::ascii_grid::convert,
            ),
        ];
        assert_eq!(cases.len(), GEOSPATIAL_FORMATS.len());
        for (fixture, format, direct) in cases {
            assert_dispatch_matches_converter(fixture, format, direct);
        }
    }

    #[test]
    fn linked_data_descriptors_keep_their_names_order_and_file_names() {
        use SourceFormat::*;

        let table: Vec<(SourceFormat, &str, &[&str], &[&str])> = LINKED_DATA_FORMATS
            .iter()
            .map(|spec| (spec.format, spec.name, spec.suffixes, spec.extensions))
            .collect();
        let expected: [(SourceFormat, &str, &[&str], &[&str]); 6] = [
            (RdfXml, "RDF-XML", &[], &["rdf"]),
            (Turtle, "TURTLE", &[], &["ttl", "nt", "nq"]),
            (JsonLd, "JSON-LD", &[], &["jsonld", "json-ld"]),
            (Graphml, "GRAPHML", &[], &["graphml"]),
            (Gexf, "GEXF", &[], &["gexf"]),
            (Xgmml, "XGMML", &[], &["xgmml"]),
        ];
        assert_eq!(table, expected);

        // An extension selects its format whatever the file holds, in any
        // letter case, and only once no file-name check has matched: a
        // later ending still wins, and an ending before the extension does
        // not.
        let directory = tempfile::tempdir().unwrap();
        let turtle = b"@prefix ex: <http://example.test/> .\nex:a ex:b ex:c .\n";
        let cases: [(&str, &[u8], SourceFormat); 14] = [
            ("GRAPH.RDF", b"{}", RdfXml),
            ("graph.ttl", b"", Turtle),
            ("graph.nt", turtle, Turtle),
            ("graph.nq", b"{}", Turtle),
            ("graph.jsonld", turtle, JsonLd),
            ("graph.json-ld", b"", JsonLd),
            ("network.graphml", turtle, Graphml),
            ("network.gexf", turtle, Gexf),
            ("network.xgmml", turtle, Xgmml),
            ("model.sbml.ttl", b"", Turtle),
            ("graph.ttl.sbml", turtle, Sbml),
            ("graph.ttl.xsd", turtle, Xsd),
            ("graph.csl.jsonld", b"{}", JsonLd),
            ("graph.ttl.json", b"{}", Json),
        ];
        for (name, body, format) in cases {
            let path = directory.path().join(name);
            fs::write(&path, body).unwrap();
            assert_eq!(SourceFormat::detect(&path).unwrap(), format, "{name}");
        }
    }

    #[test]
    fn linked_data_descriptors_convert_like_their_converters() {
        use SourceFormat::*;

        let cases: [(&str, SourceFormat, ConvertFn); 6] = [
            ("sample.rdf", RdfXml, crate::document::rdfxml::convert),
            ("sample.ttl", Turtle, crate::document::turtle::convert),
            ("sample.jsonld", JsonLd, crate::document::jsonld::convert),
            ("sample.graphml", Graphml, crate::document::graphml::convert),
            ("sample.gexf", Gexf, crate::document::gexf::convert),
            ("sample.xgmml", Xgmml, crate::document::xgmml::convert),
        ];
        assert_eq!(cases.len(), LINKED_DATA_FORMATS.len());
        for (fixture, format, direct) in cases {
            assert_dispatch_matches_converter(fixture, format, direct);
        }
    }

    #[test]
    fn process_model_descriptors_keep_their_names_order_and_file_names() {
        use SourceFormat::*;

        let table: Vec<(SourceFormat, &str, &[&str], &[&str])> = PROCESS_MODEL_FORMATS
            .iter()
            .map(|spec| (spec.format, spec.name, spec.suffixes, spec.extensions))
            .collect();
        let expected: [(SourceFormat, &str, &[&str], &[&str]); 4] = [
            (Bpmn, "BPMN", &[], &["bpmn", "bpmn2"]),
            (Dmn, "DMN", &[], &["dmn"]),
            (Cmmn, "CMMN", &[], &["cmmn"]),
            (Xmi, "XMI", &[], &["xmi"]),
        ];
        assert_eq!(table, expected);

        // An extension selects its format whatever the file holds, in any
        // letter case, and only once no file-name check has matched: a
        // later ending still wins, and an ending before the extension does
        // not.
        let directory = tempfile::tempdir().unwrap();
        let bpmn = b"<?xml version=\"1.0\"?>\
            <definitions xmlns=\"http://www.omg.org/spec/BPMN/20100524/MODEL\"/>";
        let cases: [(&str, &[u8], SourceFormat); 10] = [
            ("ORDER.BPMN", b"{}", Bpmn),
            ("order.bpmn2", b"", Bpmn),
            ("rules.dmn", bpmn, Dmn),
            ("case.cmmn", bpmn, Cmmn),
            ("model.xmi", bpmn, Xmi),
            ("model.sbml.bpmn", b"", Bpmn),
            ("order.bpmn.sbml", bpmn, Sbml),
            ("order.bpmn.xsd", bpmn, Xsd),
            ("order.bpmn.xml", bpmn, Bpmn),
            ("order.bpmn.json", b"{}", Json),
        ];
        for (name, body, format) in cases {
            let path = directory.path().join(name);
            fs::write(&path, body).unwrap();
            assert_eq!(SourceFormat::detect(&path).unwrap(), format, "{name}");
        }
    }

    #[test]
    fn process_model_descriptors_convert_like_their_converters() {
        use SourceFormat::*;

        let cases: [(&str, SourceFormat, ConvertFn); 4] = [
            ("sample_bpmn.bpmn", Bpmn, crate::document::bpmn::convert),
            ("sample_dmn.dmn", Dmn, crate::document::dmn::convert),
            ("sample_cmmn.cmmn", Cmmn, crate::document::cmmn::convert),
            ("sample_model.xmi", Xmi, crate::document::xmi::convert),
        ];
        assert_eq!(cases.len(), PROCESS_MODEL_FORMATS.len());
        for (fixture, format, direct) in cases {
            assert_dispatch_matches_converter(fixture, format, direct);
        }
    }

    #[test]
    fn chemical_structure_descriptors_keep_their_names_order_and_file_names() {
        use SourceFormat::*;

        let table: Vec<(SourceFormat, &str, &[&str], &[&str])> = CHEMICAL_STRUCTURE_FORMATS
            .iter()
            .map(|spec| (spec.format, spec.name, spec.suffixes, spec.extensions))
            .collect();
        let expected: [(SourceFormat, &str, &[&str], &[&str]); 7] = [
            (Pdb, "PDB", &[], &["pdb", "ent"]),
            (Cif, "CIF", &[], &["cif", "mmcif"]),
            (Cml, "CML", &[], &["cml"]),
            (Mol2, "MOL2", &[], &["mol2"]),
            (Rxn, "RXN", &[], &["rxn"]),
            (Mol, "MOL", &[], &["mol"]),
            (Sdf, "SDF", &[], &["sdf", "sd"]),
        ];
        // The arms the molfile and the structure-data file had in the
        // extension `match` before they moved into their descriptors.
        assert_extensions_select_like_their_arms(&[(&["mol"], Mol), (&["sdf", "sd"], Sdf)]);
        assert_eq!(table, expected);

        // An extension selects its format whatever the file holds, in any
        // letter case, and only once no file-name check has matched: a
        // later ending still wins, and an ending before the extension does
        // not.
        let directory = tempfile::tempdir().unwrap();
        let pdb = b"HEADER    TEST\nEND\n";
        let cases: [(&str, &[u8], SourceFormat); 11] = [
            ("PROTEIN.PDB", b"{}", Pdb),
            ("protein.ent", b"", Pdb),
            ("crystal.cif", pdb, Cif),
            ("crystal.mmcif", pdb, Cif),
            ("molecule.cml", pdb, Cml),
            ("molecule.mol2", pdb, Mol2),
            ("reaction.rxn", pdb, Rxn),
            ("model.sbml.pdb", b"", Pdb),
            ("protein.pdb.sbml", pdb, Sbml),
            ("protein.pdb.xsd", pdb, Xsd),
            ("protein.pdb.json", b"{}", Json),
        ];
        for (name, body, format) in cases {
            let path = directory.path().join(name);
            fs::write(&path, body).unwrap();
            assert_eq!(SourceFormat::detect(&path).unwrap(), format, "{name}");
        }
    }

    #[test]
    fn chemical_structure_descriptors_convert_like_their_converters() {
        use SourceFormat::*;

        let cases: [(&str, SourceFormat, ConvertFn); 7] = [
            ("sample.pdb", Pdb, crate::document::pdb::convert),
            ("sample.cif", Cif, crate::document::cif::convert),
            ("sample.cml", Cml, crate::document::cml::convert),
            ("sample.mol2", Mol2, crate::document::mol2::convert),
            (
                "sample_reaction.rxn",
                Rxn,
                crate::document::molfile::convert_rxn,
            ),
            // The one arm that read both passed the detected format on.
            ("sample_molecule_v3000.mol", Mol, |input, options, sink| {
                crate::document::molfile::convert(input, options, SourceFormat::Mol, sink)
            }),
            ("sample_molecules.sdf", Sdf, |input, options, sink| {
                crate::document::molfile::convert(input, options, SourceFormat::Sdf, sink)
            }),
        ];
        assert_eq!(cases.len(), CHEMICAL_STRUCTURE_FORMATS.len());
        for (fixture, format, direct) in cases {
            assert_dispatch_matches_converter(fixture, format, direct);
        }
    }

    #[test]
    fn authoring_markup_descriptors_keep_their_names_order_and_file_names() {
        use SourceFormat::*;

        let table: Vec<(SourceFormat, &str, &[&str], &[&str])> = AUTHORING_MARKUP_FORMATS
            .iter()
            .map(|spec| (spec.format, spec.name, spec.suffixes, spec.extensions))
            .collect();
        let expected: [(SourceFormat, &str, &[&str], &[&str]); 5] = [
            (Dita, "DITA", &[], &["dita", "ditamap"]),
            (Jats, "JATS", &[], &["jats", "nxml"]),
            (Quarto, "QUARTO", &[], &["qmd", "rmd", "rmarkdown"]),
            (Rst, "RST", &[], &["rst", "rest"]),
            (Org, "ORG", &[], &["org"]),
        ];
        assert_eq!(table, expected);

        // An extension selects its format whatever the file holds, in any
        // letter case, and only once no file-name check has matched: a
        // later ending still wins, and an ending before the extension does
        // not.
        let directory = tempfile::tempdir().unwrap();
        let rst = b"Title\n=====\n\nBody text.\n";
        let cases: [(&str, &[u8], SourceFormat); 15] = [
            ("TOPIC.DITA", b"{}", Dita),
            ("manual.ditamap", b"", Dita),
            ("article.jats", rst, Jats),
            ("article.nxml", rst, Jats),
            ("report.qmd", rst, Quarto),
            ("report.rmd", rst, Quarto),
            ("report.rmarkdown", b"", Quarto),
            ("guide.rst", b"{}", Rst),
            ("guide.rest", rst, Rst),
            ("notes.org", rst, Org),
            ("model.sbml.rst", b"", Rst),
            ("guide.rst.sbml", rst, Sbml),
            ("guide.rst.xsd", rst, Xsd),
            ("guide.rst.md", rst, Markdown),
            ("guide.rst.json", b"{}", Json),
        ];
        for (name, body, format) in cases {
            let path = directory.path().join(name);
            fs::write(&path, body).unwrap();
            assert_eq!(SourceFormat::detect(&path).unwrap(), format, "{name}");
        }
    }

    #[test]
    fn authoring_markup_descriptors_convert_like_their_converters() {
        use SourceFormat::*;

        let cases: [(&str, SourceFormat, ConvertFn); 5] = [
            ("sample.dita", Dita, crate::document::dita::convert),
            ("sample.jats", Jats, crate::document::jats::convert),
            ("quarto_image.qmd", Quarto, crate::document::quarto::convert),
            ("sample.rst", Rst, crate::document::rst::convert),
            ("sample.org", Org, crate::document::orgmode::convert),
        ];
        assert_eq!(cases.len(), AUTHORING_MARKUP_FORMATS.len());
        for (fixture, format, direct) in cases {
            assert_dispatch_matches_converter(fixture, format, direct);
        }
    }

    #[test]
    fn reference_and_translation_descriptors_keep_their_names_order_and_file_names() {
        use SourceFormat::*;

        let table: Vec<(SourceFormat, &str, &[&str], &[&str])> = REFERENCE_AND_TRANSLATION_FORMATS
            .iter()
            .map(|spec| (spec.format, spec.name, spec.suffixes, spec.extensions))
            .collect();
        let expected: [(SourceFormat, &str, &[&str], &[&str]); 5] = [
            (Ris, "RIS", &[], &["ris"]),
            (Po, "PO", &[], &["po", "pot"]),
            (Bib, "BIB", &[], &["bib", "bibtex"]),
            (Ttml, "TTML", &[], &["ttml", "dfxp"]),
            (Xliff, "XLIFF", &[], &["xlf", "xliff"]),
        ];
        assert_eq!(table, expected);

        // An extension selects its format whatever the file holds, in any
        // letter case, and only once no file-name check has matched: a
        // later ending still wins, and an ending before the extension does
        // not.
        let directory = tempfile::tempdir().unwrap();
        let ris = b"TY  - JOUR\nTI  - Title\nER  - \n";
        let cases: [(&str, &[u8], SourceFormat); 15] = [
            ("REFERENCES.RIS", b"{}", Ris),
            ("messages.po", b"", Po),
            ("messages.pot", ris, Po),
            ("references.bib", ris, Bib),
            ("references.bibtex", ris, Bib),
            ("captions.ttml", ris, Ttml),
            ("captions.dfxp", ris, Ttml),
            ("strings.xlf", ris, Xliff),
            ("strings.xliff", b"", Xliff),
            ("model.sbml.ris", b"", Ris),
            ("references.ris.sbml", ris, Sbml),
            ("references.ris.xsd", ris, Xsd),
            ("strings.xliff.tmx", ris, Tmx),
            ("memory.tmx.xliff", b"", Xliff),
            ("references.ris.json", b"{}", Json),
        ];
        for (name, body, format) in cases {
            let path = directory.path().join(name);
            fs::write(&path, body).unwrap();
            assert_eq!(SourceFormat::detect(&path).unwrap(), format, "{name}");
        }
    }

    #[test]
    fn reference_and_translation_descriptors_convert_like_their_converters() {
        use SourceFormat::*;

        let cases: [(&str, SourceFormat, ConvertFn); 5] = [
            ("sample.ris", Ris, crate::document::ris::convert),
            ("sample.po", Po, crate::document::po::convert),
            ("sample.bib", Bib, crate::document::bib::convert),
            ("sample.ttml", Ttml, crate::document::ttml::convert),
            ("sample.xliff", Xliff, crate::document::xliff::convert),
        ];
        assert_eq!(cases.len(), REFERENCE_AND_TRANSLATION_FORMATS.len());
        for (fixture, format, direct) in cases {
            assert_dispatch_matches_converter(fixture, format, direct);
        }
    }

    #[test]
    fn settings_and_table_descriptors_keep_their_names_order_and_file_names() {
        use SourceFormat::*;

        let table: Vec<(SourceFormat, &str, &[&str], &[&str])> = SETTINGS_AND_TABLE_FORMATS
            .iter()
            .map(|spec| (spec.format, spec.name, spec.suffixes, spec.extensions))
            .collect();
        let expected: [(SourceFormat, &str, &[&str], &[&str]); 5] = [
            (Toml, "TOML", &[], &["toml"]),
            (Properties, "JAVA PROPERTIES", &[], &["properties"]),
            (Dif, "DIF", &[], &["dif"]),
            (Sylk, "SYLK", &[], &["slk"]),
            (Arff, "ARFF", &[], &["arff"]),
        ];
        assert_eq!(table, expected);

        // An extension selects its format whatever the file holds, in any
        // letter case, and only once no file-name check has matched: a
        // later ending still wins, and an ending before the extension does
        // not.
        let directory = tempfile::tempdir().unwrap();
        let toml = b"[package]\nname = \"sample\"\n";
        let cases: [(&str, &[u8], SourceFormat); 10] = [
            ("CARGO.TOML", b"{}", Toml),
            ("app.properties", toml, Properties),
            ("sheet.dif", toml, Dif),
            ("sheet.slk", toml, Sylk),
            ("data.arff", b"", Arff),
            ("model.sbml.toml", b"", Toml),
            ("settings.toml.sbml", toml, Sbml),
            ("settings.toml.xsd", toml, Xsd),
            ("settings.toml.yaml", toml, Yaml),
            ("settings.toml.json", b"{}", Json),
        ];
        for (name, body, format) in cases {
            let path = directory.path().join(name);
            fs::write(&path, body).unwrap();
            assert_eq!(SourceFormat::detect(&path).unwrap(), format, "{name}");
        }
    }

    #[test]
    fn settings_and_table_descriptors_convert_like_their_converters() {
        use SourceFormat::*;

        let cases: [(&str, SourceFormat, ConvertFn); 5] = [
            ("sample_config.toml", Toml, crate::document::toml::convert),
            (
                "sample_properties.properties",
                Properties,
                crate::document::properties::convert,
            ),
            ("sample.dif", Dif, crate::document::dif::convert),
            ("sample.slk", Sylk, crate::document::sylk::convert),
            ("sample.arff", Arff, crate::document::arff::convert),
        ];
        assert_eq!(cases.len(), SETTINGS_AND_TABLE_FORMATS.len());
        for (fixture, format, direct) in cases {
            assert_dispatch_matches_converter(fixture, format, direct);
        }
    }

    /// One of the file-name checks that followed the GitHub workflow check
    /// in [`SourceFormat::detect`] before any of them moved into a
    /// descriptor.
    enum TrailingCheck {
        /// A hand-written check: the whole lower-case name is one of
        /// `whole`, or it ends with one of `endings`.
        Names {
            format: SourceFormat,
            whole: &'static [&'static str],
            endings: &'static [&'static str],
        },
        /// The JUnit rule for a name that starts with `test-` and ends with
        /// `.xml`.
        TestXml,
        /// A family that was already a table of descriptors and keeps its
        /// place.
        Family(&'static [FormatSpec]),
    }

    /// The checks from JUnit to the DICOM names, in the order they were
    /// written before the registry: the first one a name met was its format.
    const TRAILING_FILE_NAME_CHECKS: &[TrailingCheck] = &[
        TrailingCheck::Names {
            format: SourceFormat::Junit,
            whole: &["junit.xml", "test-results.xml", "test-report.xml"],
            endings: &[".junit.xml", ".junit-report.xml", ".test-results.xml"],
        },
        TrailingCheck::TestXml,
        TrailingCheck::Names {
            format: SourceFormat::Coverage,
            whole: &["jacoco.xml", "cobertura.xml", "coverage.xml"],
            endings: &[".jacoco.xml", ".cobertura.xml", ".coverage.xml"],
        },
        TrailingCheck::Names {
            format: SourceFormat::Lcov,
            whole: &["lcov.info", "coverage.info"],
            endings: &[".lcov.info"],
        },
        TrailingCheck::Names {
            format: SourceFormat::OpenFoamField,
            whole: &[],
            endings: &[".foamfield", ".foam-field"],
        },
        TrailingCheck::Family(JSON_RECORD_FORMATS),
        TrailingCheck::Names {
            format: SourceFormat::Sarif,
            whole: &[],
            endings: &[".sarif", ".sarif.json"],
        },
        TrailingCheck::Names {
            format: SourceFormat::TerraformPlan,
            whole: &["tfplan.json", "terraform-plan.json"],
            endings: &[".tfplan.json", ".terraform-plan.json"],
        },
        TrailingCheck::Names {
            format: SourceFormat::CycloneDx,
            whole: &["bom.json", "bom.xml"],
            endings: &[".cdx.json", ".cdx.xml"],
        },
        TrailingCheck::Names {
            format: SourceFormat::Spdx,
            whole: &["spdx.json", "sbom.spdx.json", "spdx"],
            endings: &[".spdx.json", ".spdx", ".spdx.txt"],
        },
        TrailingCheck::Names {
            format: SourceFormat::StixJson,
            whole: &[],
            endings: &[".stix.json", ".stix-json", ".stix"],
        },
        TrailingCheck::Names {
            format: SourceFormat::TaxiiJson,
            whole: &[],
            endings: &[".taxii.json", ".taxii-json", ".taxii"],
        },
        TrailingCheck::Family(ASAM_OPENX_FORMATS),
        TrailingCheck::Names {
            format: SourceFormat::Wsdl,
            whole: &[],
            endings: &[".wsdl", ".wsdl.xml"],
        },
        TrailingCheck::Names {
            format: SourceFormat::Opml,
            whole: &[],
            endings: &[".opml", ".opml.xml"],
        },
        TrailingCheck::Names {
            format: SourceFormat::Plist,
            whole: &[],
            endings: &[".plist", ".plist.xml"],
        },
        TrailingCheck::Family(ARCHIVAL_DESCRIPTION_FORMATS),
        TrailingCheck::Names {
            format: SourceFormat::Iso19115,
            whole: &[],
            endings: &[
                ".iso19115",
                ".iso19115.xml",
                ".iso19139",
                ".iso19139.xml",
                ".gmd.xml",
            ],
        },
        TrailingCheck::Names {
            format: SourceFormat::Ubl,
            whole: &[],
            endings: &[".ubl", ".ubl.xml"],
        },
        TrailingCheck::Names {
            format: SourceFormat::Xbrl,
            whole: &[],
            endings: &[".xbrl", ".xbrl.xml", ".xbrli"],
        },
        TrailingCheck::Names {
            format: SourceFormat::Fdf,
            whole: &[],
            endings: &[".fdf"],
        },
        TrailingCheck::Names {
            format: SourceFormat::Xfdf,
            whole: &[],
            endings: &[".xfdf", ".xfdf.xml"],
        },
        TrailingCheck::Names {
            format: SourceFormat::LandXml,
            whole: &[],
            endings: &[".landxml", ".landxml.xml"],
        },
        TrailingCheck::Names {
            format: SourceFormat::Mathml,
            whole: &[],
            endings: &[".mathml", ".mathml.xml", ".mml"],
        },
        TrailingCheck::Names {
            format: SourceFormat::S1000d,
            whole: &[],
            endings: &[".s1000d", ".dmodule", ".dmodule.xml"],
        },
        TrailingCheck::Family(LIBRARY_RECORD_FORMATS),
        TrailingCheck::Names {
            format: SourceFormat::CityGml,
            whole: &[],
            endings: &[".citygml", ".citygml.xml", ".citygml.gml"],
        },
        TrailingCheck::Names {
            format: SourceFormat::CityJson,
            whole: &[],
            endings: &[".cityjson", ".city.json", ".cityjson.json"],
        },
        TrailingCheck::Names {
            format: SourceFormat::Chart,
            whole: &[],
            endings: &[".chart.json"],
        },
        TrailingCheck::Names {
            format: SourceFormat::Fb2,
            whole: &[],
            endings: &[".fb2.zip"],
        },
        TrailingCheck::Names {
            format: SourceFormat::Nifti,
            whole: &[],
            endings: &[".nii.gz"],
        },
        TrailingCheck::Names {
            format: SourceFormat::Fits,
            whole: &[],
            endings: &[".fits.gz"],
        },
        TrailingCheck::Names {
            format: SourceFormat::Mrc,
            whole: &[],
            endings: &[".mrc.gz"],
        },
        TrailingCheck::Names {
            format: SourceFormat::Excalidraw,
            whole: &[],
            endings: &[".excalidraw.json"],
        },
        TrailingCheck::Names {
            format: SourceFormat::Drawio,
            whole: &[],
            endings: &[".drawio.xml", ".dio.xml"],
        },
        TrailingCheck::Names {
            format: SourceFormat::Openapi,
            whole: &[],
            endings: &[
                ".openapi.json",
                ".swagger.json",
                ".openapi.yaml",
                ".openapi.yml",
                ".swagger.yaml",
                ".swagger.yml",
            ],
        },
        TrailingCheck::Names {
            format: SourceFormat::Asyncapi,
            whole: &[],
            endings: &[".asyncapi.json", ".asyncapi.yaml", ".asyncapi.yml"],
        },
        TrailingCheck::Names {
            format: SourceFormat::Warc,
            whole: &[],
            endings: &[".warc", ".warc.gz"],
        },
        TrailingCheck::Names {
            format: SourceFormat::Postman,
            whole: &[],
            endings: &[".postman_collection.json"],
        },
        TrailingCheck::Names {
            format: SourceFormat::Graphql,
            whole: &[],
            endings: &[".graphql", ".graphqls"],
        },
        TrailingCheck::Names {
            format: SourceFormat::Protobuf,
            whole: &[],
            endings: &[".proto"],
        },
        TrailingCheck::Names {
            format: SourceFormat::Kubernetes,
            whole: &[],
            endings: &[
                ".k8s.yaml",
                ".k8s.yml",
                ".kubernetes.yaml",
                ".kubernetes.yml",
                ".kube.yaml",
                ".kube.yml",
            ],
        },
        TrailingCheck::Names {
            format: SourceFormat::Compose,
            whole: &[
                "compose.yaml",
                "compose.yml",
                "docker-compose.yaml",
                "docker-compose.yml",
            ],
            endings: &[".compose.yaml", ".compose.yml"],
        },
        TrailingCheck::Names {
            format: SourceFormat::JsonSchema,
            whole: &[],
            endings: &[
                ".schema.json",
                ".jsonschema",
                ".schema.yaml",
                ".schema.yml",
                ".jsonschema.yaml",
                ".jsonschema.yml",
            ],
        },
        TrailingCheck::Names {
            format: SourceFormat::DicomDir,
            whole: &["dicomdir"],
            endings: &[".dicomdir"],
        },
        TrailingCheck::Names {
            format: SourceFormat::DicomSr,
            whole: &[],
            endings: &[".dicom-sr", ".dicom-sr.dcm", ".sr.dcm"],
        },
    ];

    /// The format the file-name checks gave `name` before the registry: the
    /// leading checks, the XML tooling and web service families (which
    /// stood before JUnit from the start), then
    /// [`TRAILING_FILE_NAME_CHECKS`].
    fn file_name_format_before_the_registry(name: &str) -> Option<SourceFormat> {
        let lower = name.to_ascii_lowercase();
        leading_file_name_format(&lower)
            .or_else(|| format_of_file_name(XML_TOOLING_FORMATS, &lower))
            .or_else(|| format_of_file_name(WEB_SERVICE_FORMATS, &lower))
            .or_else(|| {
                TRAILING_FILE_NAME_CHECKS
                    .iter()
                    .find_map(|check| match check {
                        TrailingCheck::Names {
                            format,
                            whole,
                            endings,
                        } => (whole.contains(&lower.as_str())
                            || endings.iter().any(|ending| lower.ends_with(ending)))
                        .then_some(*format),
                        TrailingCheck::TestXml => (lower.starts_with("test-")
                            && lower.ends_with(".xml"))
                        .then_some(SourceFormat::Junit),
                        TrailingCheck::Family(family) => format_of_file_name(family, &lower),
                    })
            })
    }

    #[test]
    fn trailing_file_name_checks_pick_the_format_they_picked_before_the_registry() {
        // The checks after JUnit keep their place behind the `test-*.xml`
        // rule, and some are tried in a different order now that their
        // formats are grouped into families. Every name that ends with one
        // of the endings, alone, after another ending or after `test-`, and
        // every whole-name match, still gets the format the checks gave it
        // in their written order. None of these names needs the file: the
        // name alone decides.
        let mut endings: Vec<&str> = LEADING_FILE_NAME_CHECKS
            .iter()
            .flat_map(|(_, endings)| endings.iter().copied())
            .collect();
        let mut whole_names: Vec<&str> = Vec::new();
        let family_endings = |family: &'static [FormatSpec]| {
            family
                .iter()
                .flat_map(|spec| spec.suffixes.iter().copied())
                .collect::<Vec<_>>()
        };
        endings.extend(family_endings(XML_TOOLING_FORMATS));
        endings.extend(family_endings(WEB_SERVICE_FORMATS));
        for check in TRAILING_FILE_NAME_CHECKS {
            match check {
                TrailingCheck::Names {
                    whole,
                    endings: own,
                    ..
                } => {
                    whole_names.extend(whole.iter().copied());
                    endings.extend(own.iter().copied());
                }
                TrailingCheck::TestXml => endings.push(".xml"),
                TrailingCheck::Family(family) => endings.extend(family_endings(family)),
            }
        }

        let directory = Path::new("no-such-directory");
        let mut checked = 0;
        let mut check = |name: &str| {
            let expected = file_name_format_before_the_registry(name);
            // A bare `.xml` name is decided by the content, not by a name.
            if expected.is_some() {
                assert_eq!(
                    SourceFormat::detect(&directory.join(name)).ok(),
                    expected,
                    "{name}"
                );
                checked += 1;
            }
        };
        for last in &endings {
            let name = format!("input{last}");
            check(&name);
            check(&name.to_ascii_uppercase());
            check(&format!("test-input{last}"));
            for first in &endings {
                check(&format!("input{first}{last}"));
                check(&format!("test-input{first}{last}"));
            }
            for whole in &whole_names {
                check(&format!("{whole}{last}"));
            }
        }
        for whole in &whole_names {
            check(whole);
            check(&whole.to_ascii_uppercase());
            check(&format!("input.{whole}"));
            check(&format!("test-{whole}"));
        }
        assert!(checked > 40_000, "{checked}");
    }

    #[test]
    fn threat_intelligence_descriptors_keep_their_names_order_and_file_names() {
        use SourceFormat::*;

        let table: Vec<(SourceFormat, &str, &[&str], &[&str])> = THREAT_INTELLIGENCE_FORMATS
            .iter()
            .map(|spec| (spec.format, spec.name, spec.suffixes, spec.extensions))
            .collect();
        let expected: [(SourceFormat, &str, &[&str], &[&str]); 2] = [
            (
                StixJson,
                "STIX-JSON",
                &[".stix.json", ".stix-json", ".stix"],
                &[],
            ),
            (
                TaxiiJson,
                "TAXII-JSON",
                &[".taxii.json", ".taxii-json", ".taxii"],
                &[],
            ),
        ];
        assert_eq!(table, expected);

        // The family keeps its place: the SBOM names before it still win,
        // its endings win over the ASAM OpenX endings after it and over the
        // content, and a plain `.json` file is still sniffed.
        let directory = tempfile::tempdir().unwrap();
        let stix = br#"{"type":"bundle","id":"bundle--1","objects":[]}"#;
        let cases: [(&str, &[u8], SourceFormat); 10] = [
            ("FEED.STIX.JSON", b"{}", StixJson),
            ("feed.stix-json", b"", StixJson),
            ("feed.stix", b"", StixJson),
            ("feed.taxii.json", stix, TaxiiJson),
            ("feed.taxii-json", b"", TaxiiJson),
            ("feed.stix.taxii", b"", TaxiiJson),
            ("feed.stix.spdx", b"", Spdx),
            ("feed.openlabel.stix", b"", StixJson),
            ("feed.stix.openlabel", b"", OpenLabel),
            ("feed.stix.txt", stix, Text),
        ];
        for (name, body, format) in cases {
            let path = directory.path().join(name);
            fs::write(&path, body).unwrap();
            assert_eq!(SourceFormat::detect(&path).unwrap(), format, "{name}");
        }
    }

    #[test]
    fn threat_intelligence_descriptors_convert_like_their_converters() {
        use SourceFormat::*;

        let cases: [(&str, SourceFormat, ConvertFn); 2] = [
            ("sample.stix.json", StixJson, crate::document::stix::convert),
            (
                "sample.taxii.json",
                TaxiiJson,
                crate::document::taxii::convert,
            ),
        ];
        assert_eq!(cases.len(), THREAT_INTELLIGENCE_FORMATS.len());
        for (fixture, format, direct) in cases {
            assert_dispatch_matches_converter(fixture, format, direct);
        }
    }

    #[test]
    fn standard_document_descriptors_keep_their_names_order_and_file_names() {
        use SourceFormat::*;

        let table: Vec<(SourceFormat, &str, &[&str], &[&str])> = STANDARD_DOCUMENT_FORMATS
            .iter()
            .map(|spec| (spec.format, spec.name, spec.suffixes, spec.extensions))
            .collect();
        let expected: [(SourceFormat, &str, &[&str], &[&str]); 9] = [
            (Wsdl, "WSDL", &[".wsdl", ".wsdl.xml"], &["wsdl"]),
            (Opml, "OPML", &[".opml", ".opml.xml"], &["opml"]),
            (Plist, "PLIST", &[".plist", ".plist.xml"], &["plist"]),
            (
                Iso19115,
                "ISO 19115",
                &[
                    ".iso19115",
                    ".iso19115.xml",
                    ".iso19139",
                    ".iso19139.xml",
                    ".gmd.xml",
                ],
                &["iso19115", "iso19139", "gmd"],
            ),
            (Ubl, "UBL", &[".ubl", ".ubl.xml"], &["ubl"]),
            (
                Xbrl,
                "XBRL",
                &[".xbrl", ".xbrl.xml", ".xbrli"],
                &["xbrl", "xbrli"],
            ),
            (
                LandXml,
                "LANDXML",
                &[".landxml", ".landxml.xml"],
                &["landxml"],
            ),
            (
                Mathml,
                "MATHML",
                &[".mathml", ".mathml.xml", ".mml"],
                &["mathml", "mml"],
            ),
            (
                S1000d,
                "S1000D",
                &[".s1000d", ".dmodule", ".dmodule.xml"],
                &["s1000d", "dmodule"],
            ),
        ];
        assert_eq!(table, expected);

        // `gmd` is the only extension that is not also an ending of its
        // format; no other descriptor claims any of them.
        for spec in STANDARD_DOCUMENT_FORMATS {
            for extension in spec.extensions {
                assert_eq!(format_of_extension(extension), Some(spec.format));
                let ending = format!(".{extension}");
                assert_eq!(
                    spec.suffixes.contains(&ending.as_str()),
                    *extension != "gmd",
                    "{ending}"
                );
            }
        }

        // The family stays behind the JUnit rule for `test-*.xml` and
        // behind the ASAM OpenX endings; its endings win over the archival
        // descriptions, FDF, XFDF and the library records, which are tried
        // after it, and over the content.
        let directory = tempfile::tempdir().unwrap();
        let wsdl = b"<?xml version=\"1.0\"?>\
            <definitions xmlns=\"http://schemas.xmlsoap.org/wsdl/\"/>";
        let cases: [(&str, &[u8], SourceFormat); 30] = [
            ("SERVICE.WSDL", b"{}", Wsdl),
            ("service.wsdl.xml", b"", Wsdl),
            ("test-service.wsdl.xml", wsdl, Junit),
            ("test-service.wsdl", b"", Wsdl),
            ("feeds.opml", wsdl, Opml),
            ("feeds.opml.xml", b"", Opml),
            ("info.plist", wsdl, Plist),
            ("info.plist.xml", b"", Plist),
            ("meta.iso19115", b"", Iso19115),
            ("meta.iso19139.xml", wsdl, Iso19115),
            ("meta.gmd.xml", wsdl, Iso19115),
            ("meta.GMD", b"", Iso19115),
            ("invoice.ubl.xml", wsdl, Ubl),
            ("report.xbrl", b"", Xbrl),
            ("report.xbrli", wsdl, Xbrl),
            ("site.landxml.xml", wsdl, LandXml),
            ("formula.mml", wsdl, Mathml),
            ("formula.mathml.xml", b"", Mathml),
            ("module.dmodule", wsdl, S1000d),
            ("module.s1000d", b"", S1000d),
            ("road.opendrive.xml.wsdl", b"", Wsdl),
            ("service.wsdl.opencrg", b"", OpenCrg),
            ("doc.tei.ubl", b"", Ubl),
            ("doc.ubl.tei", b"", Tei),
            ("form.fdf.mml", b"", Mathml),
            ("form.mml.fdf", b"", Fdf),
            ("form.xbrl.xfdf.xml", b"", Xfdf),
            ("record.mods.dmodule", b"", S1000d),
            ("record.dmodule.mods", b"", Mods),
            ("service.wsdl.json", b"{}", Json),
        ];
        for (name, body, format) in cases {
            let path = directory.path().join(name);
            fs::write(&path, body).unwrap();
            assert_eq!(SourceFormat::detect(&path).unwrap(), format, "{name}");
        }
    }

    #[test]
    fn standard_document_descriptors_convert_like_their_converters() {
        use SourceFormat::*;

        let cases: [(&str, SourceFormat, ConvertFn); 9] = [
            ("sample.wsdl", Wsdl, crate::document::wsdl::convert),
            ("sample.opml", Opml, crate::document::opml::convert),
            ("sample.plist", Plist, crate::document::plist::convert),
            (
                "sample.iso19115.xml",
                Iso19115,
                crate::document::iso19115::convert,
            ),
            ("sample.ubl.xml", Ubl, crate::document::ubl::convert),
            ("sample.xbrl.xml", Xbrl, crate::document::xbrl::convert),
            ("sample.landxml", LandXml, crate::document::landxml::convert),
            ("sample.mathml", Mathml, crate::document::mathml::convert),
            ("sample.s1000d", S1000d, crate::document::s1000d::convert),
        ];
        assert_eq!(cases.len(), STANDARD_DOCUMENT_FORMATS.len());
        for (fixture, format, direct) in cases {
            assert_dispatch_matches_converter(fixture, format, direct);
        }
    }

    #[test]
    fn city_model_descriptors_keep_their_names_order_and_file_names() {
        use SourceFormat::*;

        let table: Vec<(SourceFormat, &str, &[&str], &[&str])> = CITY_MODEL_FORMATS
            .iter()
            .map(|spec| (spec.format, spec.name, spec.suffixes, spec.extensions))
            .collect();
        let expected: [(SourceFormat, &str, &[&str], &[&str]); 2] = [
            (
                CityGml,
                "CITYGML",
                &[".citygml", ".citygml.xml", ".citygml.gml"],
                &[],
            ),
            (
                CityJson,
                "CITYJSON",
                &[".cityjson", ".city.json", ".cityjson.json"],
                &[],
            ),
        ];
        assert_eq!(table, expected);

        // The family keeps its place after the library records and before
        // the `.chart.json` check; `.gml` and `.json` files are still
        // decided by their content.
        let directory = tempfile::tempdir().unwrap();
        let citygml = b"<?xml version=\"1.0\"?>\
            <CityModel xmlns=\"http://www.opengis.net/citygml/2.0\"/>";
        let cityjson = br#"{"type":"CityJSON","version":"2.0","CityObjects":{},"vertices":[]}"#;
        let cases: [(&str, &[u8], SourceFormat); 13] = [
            ("TOWN.CITYGML", b"{}", CityGml),
            ("town.citygml.xml", b"", CityGml),
            ("town.citygml.gml", b"", CityGml),
            ("town.gml", citygml, CityGml),
            ("town.cityjson", b"", CityJson),
            ("town.city.json", b"", CityJson),
            ("town.cityjson.json", b"", CityJson),
            ("town.json", cityjson, CityJson),
            ("test-town.citygml.xml", citygml, Junit),
            ("town.citygml.mods", b"", Mods),
            ("town.mods.citygml", b"", CityGml),
            ("town.cityjson.chart.json", b"", Chart),
            ("town.chart.json.cityjson", b"", CityJson),
        ];
        for (name, body, format) in cases {
            let path = directory.path().join(name);
            fs::write(&path, body).unwrap();
            assert_eq!(SourceFormat::detect(&path).unwrap(), format, "{name}");
        }
    }

    #[test]
    fn city_model_descriptors_convert_like_their_converters() {
        use SourceFormat::*;

        let cases: [(&str, SourceFormat, ConvertFn); 2] = [
            ("sample.citygml", CityGml, crate::document::citygml::convert),
            (
                "sample.cityjson",
                CityJson,
                crate::document::cityjson::convert,
            ),
        ];
        assert_eq!(cases.len(), CITY_MODEL_FORMATS.len());
        for (fixture, format, direct) in cases {
            assert_dispatch_matches_converter(fixture, format, direct);
        }
    }

    #[test]
    fn compound_ending_descriptors_keep_their_names_order_and_file_names() {
        use SourceFormat::*;

        type Row = (
            SourceFormat,
            &'static str,
            &'static [&'static str],
            &'static [&'static str],
            &'static [&'static str],
        );
        let table: Vec<Row> = COMPOUND_ENDING_FORMATS
            .iter()
            .map(|spec| {
                (
                    spec.format,
                    spec.name,
                    spec.file_names,
                    spec.suffixes,
                    spec.extensions,
                )
            })
            .collect();
        let expected: [Row; 16] = [
            (Chart, "CHART", &[], &[".chart.json"], &["chart"]),
            (Fb2, "FB2", &[], &[".fb2.zip"], &["fb2"]),
            (Nifti, "NIFTI", &[], &[".nii.gz"], &["nii"]),
            (Fits, "FITS", &[], &[".fits.gz"], &["fits", "fit", "fts"]),
            (Mrc, "MRC", &[], &[".mrc.gz"], &["mrc", "map"]),
            (
                Excalidraw,
                "EXCALIDRAW",
                &[],
                &[".excalidraw.json"],
                &["excalidraw"],
            ),
            (
                Drawio,
                "DRAWIO",
                &[],
                &[".drawio.xml", ".dio.xml"],
                &["drawio", "dio"],
            ),
            (
                Openapi,
                "OPENAPI",
                &[],
                &[
                    ".openapi.json",
                    ".swagger.json",
                    ".openapi.yaml",
                    ".openapi.yml",
                    ".swagger.yaml",
                    ".swagger.yml",
                ],
                &[],
            ),
            (
                Asyncapi,
                "ASYNCAPI",
                &[],
                &[".asyncapi.json", ".asyncapi.yaml", ".asyncapi.yml"],
                &[],
            ),
            (Warc, "WARC", &[], &[".warc", ".warc.gz"], &["warc"]),
            (
                Postman,
                "POSTMAN",
                &[],
                &[".postman_collection.json"],
                &["postman_collection"],
            ),
            (
                Graphql,
                "GRAPHQL",
                &[],
                &[".graphql", ".graphqls"],
                &["graphql", "graphqls", "gql"],
            ),
            (Protobuf, "PROTOBUF", &[], &[".proto"], &["proto"]),
            (
                Kubernetes,
                "KUBERNETES",
                &[],
                &[
                    ".k8s.yaml",
                    ".k8s.yml",
                    ".kubernetes.yaml",
                    ".kubernetes.yml",
                    ".kube.yaml",
                    ".kube.yml",
                ],
                &[],
            ),
            (
                Compose,
                "COMPOSE",
                &[
                    "compose.yaml",
                    "compose.yml",
                    "docker-compose.yaml",
                    "docker-compose.yml",
                ],
                &[".compose.yaml", ".compose.yml"],
                &[],
            ),
            (
                JsonSchema,
                "JSONSCHEMA",
                &[],
                &[
                    ".schema.json",
                    ".jsonschema",
                    ".schema.yaml",
                    ".schema.yml",
                    ".jsonschema.yaml",
                    ".jsonschema.yml",
                ],
                &[],
            ),
        ];
        assert_eq!(table, expected);

        // No other descriptor claims these extensions, so looking them up
        // after the remaining extension arms gives the same format.
        for spec in COMPOUND_ENDING_FORMATS {
            for extension in spec.extensions {
                assert_eq!(format_of_extension(extension), Some(spec.format));
            }
        }

        // The family keeps its place: the JUnit rule and the endings before
        // it still win, its names win over the DICOM names after it and
        // over the content, a whole file name matches only as the whole
        // name, and names without one of its endings are still decided by
        // their extension and content.
        let directory = tempfile::tempdir().unwrap();
        let kubernetes = b"apiVersion: v1\nkind: ConfigMap\nmetadata:\n  name: a\n";
        let schema =
            br#"{"$schema":"https://json-schema.org/draft/2020-12/schema","type":"object"}"#;
        let cases: [(&str, &[u8], SourceFormat); 48] = [
            ("SALES.CHART.JSON", b"{}", Chart),
            ("sales.chart", b"", Chart),
            ("book.fb2.zip", b"", Fb2),
            ("book.fb2", b"", Fb2),
            ("brain.nii.gz", b"", Nifti),
            ("brain.nii", b"", Nifti),
            ("sky.fits.gz", b"", Fits),
            ("sky.fit", b"", Fits),
            ("sky.FTS", b"", Fits),
            ("density.mrc.gz", b"", Mrc),
            ("density.map", b"", Mrc),
            ("sketch.excalidraw.json", schema, Excalidraw),
            ("sketch.excalidraw", b"", Excalidraw),
            ("page.drawio.xml", b"", Drawio),
            ("page.dio.xml", b"", Drawio),
            ("page.dio", b"", Drawio),
            ("test-page.drawio.xml", b"", Junit),
            ("api.openapi.json", schema, Openapi),
            ("api.swagger.yml", kubernetes, Openapi),
            ("events.asyncapi.yaml", kubernetes, Asyncapi),
            ("crawl.warc.gz", b"", Warc),
            ("crawl.warc", b"", Warc),
            ("api.postman_collection.json", schema, Postman),
            ("api.postman_collection", b"", Postman),
            ("api.graphqls", b"", Graphql),
            ("api.gql", b"", Graphql),
            ("api.proto", b"", Protobuf),
            ("app.k8s.yaml", b"", Kubernetes),
            ("app.kube.yml", b"", Kubernetes),
            ("app.kubernetes.yaml", b"", Kubernetes),
            ("compose.yaml", kubernetes, Compose),
            ("COMPOSE.YML", kubernetes, Compose),
            ("docker-compose.yaml", kubernetes, Compose),
            ("Docker-Compose.yml", kubernetes, Compose),
            ("web.compose.yaml", kubernetes, Compose),
            ("mycompose.yaml", kubernetes, Kubernetes),
            ("xdocker-compose.yml", kubernetes, Kubernetes),
            ("compose.yaml.txt", kubernetes, Text),
            ("order.schema.json", b"{}", JsonSchema),
            ("order.jsonschema", b"", JsonSchema),
            ("order.schema.yml", kubernetes, JsonSchema),
            ("order.json", schema, JsonSchema),
            ("town.cityjson.chart.json", b"", Chart),
            ("sales.chart.json.cityjson", b"", CityJson),
            ("sales.chart.json.dicomdir", b"", DicomDir),
            ("scan.dicomdir.proto", b"", Protobuf),
            ("api.openapi.yaml.k8s.yaml", b"", Kubernetes),
            ("app.k8s.yaml.schema.yaml", b"", JsonSchema),
        ];
        for (name, body, format) in cases {
            let path = directory.path().join(name);
            fs::write(&path, body).unwrap();
            assert_eq!(SourceFormat::detect(&path).unwrap(), format, "{name}");
        }
    }

    #[test]
    fn compound_ending_descriptors_convert_like_their_converters() {
        use SourceFormat::*;

        let cases: [(&str, SourceFormat, ConvertFn); 13] = [
            ("sample.fb2", Fb2, crate::document::fb2::convert),
            ("sample.nii.gz", Nifti, crate::document::nifti::convert),
            ("sample.fits.gz", Fits, crate::document::fits::convert),
            ("sample.mrc.gz", Mrc, crate::document::mrc::convert),
            ("goal/corpus/flow.drawio", Drawio, crate::drawio::convert),
            (
                "sample.openapi.yaml",
                Openapi,
                crate::document::openapi::convert,
            ),
            (
                "sample.asyncapi.json",
                Asyncapi,
                crate::document::asyncapi::convert,
            ),
            ("sample.warc.gz", Warc, crate::document::warc::convert),
            (
                "sample.postman_collection.json",
                Postman,
                crate::document::postman::convert,
            ),
            ("sample.graphql", Graphql, crate::document::graphql::convert),
            ("sample.proto", Protobuf, crate::document::protobuf::convert),
            (
                "sample.k8s.yaml",
                Kubernetes,
                crate::document::kubernetes::convert,
            ),
            (
                "sample.schema.json",
                JsonSchema,
                crate::document::jsonschema::convert,
            ),
        ];
        for (fixture, format, direct) in cases {
            assert_dispatch_matches_converter(fixture, format, direct);
        }

        // The repository has no chart or Excalidraw fixture, and its Compose
        // fixture is not named by one of the whole file names; small
        // synthetic files stand in.
        let directory = tempfile::tempdir().unwrap();
        let written: [(&str, &[u8], SourceFormat, ConvertFn); 3] = [
            (
                "sales.chart.json",
                br#"{"type":"bar","title":"Sales","labels":["Q1","Q2"],"series":[{"name":"2026","data":[10.0,20.0]}]}"#,
                Chart,
                crate::chart::convert,
            ),
            (
                "sketch.excalidraw.json",
                br##"{"type":"excalidraw","version":2,"elements":[{"id":"box1","type":"rectangle","x":100,"y":100,"width":200,"height":120,"strokeColor":"#1e1e1e","backgroundColor":"#a5d8ff","strokeWidth":2}]}"##,
                Excalidraw,
                crate::diagram::excalidraw::convert,
            ),
            (
                "docker-compose.yml",
                b"services:\n  web:\n    image: example/web:1\n    ports:\n      - \"8080:80\"\n",
                Compose,
                crate::document::compose::convert,
            ),
        ];
        assert_eq!(cases.len() + written.len(), COMPOUND_ENDING_FORMATS.len());
        for (name, body, format, direct) in written {
            let path = directory.path().join(name);
            fs::write(&path, body).unwrap();
            assert_dispatch_matches_converter_at(&path, format, direct);
        }
    }

    #[test]
    fn report_descriptors_keep_their_names_order_and_file_names() {
        use SourceFormat::*;

        type Row = (
            SourceFormat,
            &'static str,
            &'static [&'static str],
            &'static [&'static str],
            &'static [&'static str],
        );
        let rows = |family: &'static [FormatSpec]| -> Vec<Row> {
            family
                .iter()
                .map(|spec| {
                    (
                        spec.format,
                        spec.name,
                        spec.file_names,
                        spec.suffixes,
                        spec.extensions,
                    )
                })
                .collect()
        };
        let test_reports: [Row; 3] = [
            (
                Junit,
                "JUNIT",
                &["junit.xml", "test-results.xml", "test-report.xml"],
                &[".junit.xml", ".junit-report.xml", ".test-results.xml"],
                &[],
            ),
            (
                Coverage,
                "COVERAGE",
                &["jacoco.xml", "cobertura.xml", "coverage.xml"],
                &[".jacoco.xml", ".cobertura.xml", ".coverage.xml"],
                &[],
            ),
            (
                Lcov,
                "LCOV",
                &["lcov.info", "coverage.info"],
                &[".lcov.info"],
                &[],
            ),
        ];
        assert_eq!(rows(TEST_REPORT_FORMATS), test_reports);
        let build_reports: [Row; 4] = [
            (Sarif, "SARIF", &[], &[".sarif", ".sarif.json"], &[]),
            (
                TerraformPlan,
                "TERRAFORM-PLAN",
                &["tfplan.json", "terraform-plan.json"],
                &[".tfplan.json", ".terraform-plan.json"],
                &[],
            ),
            (
                CycloneDx,
                "CYCLONEDX",
                &["bom.json", "bom.xml"],
                &[".cdx.json", ".cdx.xml"],
                &[],
            ),
            (
                Spdx,
                "SPDX",
                &["spdx.json", "sbom.spdx.json", "spdx"],
                &[".spdx.json", ".spdx", ".spdx.txt"],
                &[],
            ),
        ];
        assert_eq!(rows(BUILD_REPORT_FORMATS), build_reports);

        // The families keep their places: the families before JUnit still
        // win, the `test-*.xml` rule still wins over every later name, a
        // whole file name matches only as the whole name, and names that
        // match nothing here are still decided by their content.
        let directory = tempfile::tempdir().unwrap();
        let junit = b"<?xml version=\"1.0\"?><testsuite name=\"a\" tests=\"0\"/>";
        let plain = b"<?xml version=\"1.0\"?><notes/>";
        let cases: [(&str, &[u8], SourceFormat); 40] = [
            ("junit.xml", plain, Junit),
            ("JUnit.XML", plain, Junit),
            ("test-results.xml", plain, Junit),
            ("test-report.xml", plain, Junit),
            ("unit.junit.xml", plain, Junit),
            ("unit.junit-report.xml", b"", Junit),
            ("unit.test-results.xml", b"", Junit),
            ("TEST-com.example.AppTest.xml", plain, Junit),
            ("test-unit.jacoco.xml", plain, Junit),
            ("test-bom.xml", plain, Junit),
            ("test-unit.xsd.xml", plain, Xsd),
            ("test-unit.sbml.xml", plain, Sbml),
            ("myjunit.xml", plain, Xml),
            ("myjunit.xml", junit, Junit),
            ("jacoco.xml", plain, Coverage),
            ("cobertura.xml", plain, Coverage),
            ("Coverage.xml", plain, Coverage),
            ("unit.cobertura.xml", plain, Coverage),
            ("unit.coverage.xml", b"", Coverage),
            ("unit.junit.xml.jacoco.xml", b"", Coverage),
            ("unit.jacoco.xml.junit.xml", b"", Junit),
            ("lcov.info", b"", Lcov),
            ("coverage.info", b"", Lcov),
            ("unit.lcov.info", b"", Lcov),
            ("scan.sarif", plain, Sarif),
            ("scan.sarif.json", b"{}", Sarif),
            ("scan.csl.json.sarif", b"", Sarif),
            ("scan.sarif.csl.json", b"", CslJson),
            ("tfplan.json", b"{}", TerraformPlan),
            ("Terraform-Plan.json", b"{}", TerraformPlan),
            ("prod.tfplan.json", b"{}", TerraformPlan),
            ("mytfplan.json", b"{}", Json),
            ("bom.json", b"{}", CycloneDx),
            ("bom.xml", plain, CycloneDx),
            ("app.cdx.xml", plain, CycloneDx),
            ("mybom.json", b"{}", Json),
            ("spdx", b"", Spdx),
            ("sbom.spdx.json", b"{}", Spdx),
            ("app.spdx.txt", b"", Spdx),
            ("app.spdx.stix", b"", StixJson),
        ];
        for (name, body, format) in cases {
            let path = directory.path().join(name);
            fs::write(&path, body).unwrap();
            assert_eq!(SourceFormat::detect(&path).unwrap(), format, "{name}");
        }
    }

    #[test]
    fn report_descriptors_convert_like_their_converters() {
        use SourceFormat::*;

        let cases: [(&str, SourceFormat, ConvertFn); 7] = [
            ("sample.junit.xml", Junit, crate::document::junit::convert),
            (
                "sample.jacoco.xml",
                Coverage,
                crate::document::coverage::convert,
            ),
            ("sample.lcov.info", Lcov, crate::document::lcov::convert),
            ("sample.sarif", Sarif, crate::document::sarif::convert),
            (
                "sample.tfplan.json",
                TerraformPlan,
                crate::document::terraform::convert,
            ),
            (
                "sample.cdx.json",
                CycloneDx,
                crate::document::cyclonedx::convert,
            ),
            ("sample.spdx.json", Spdx, crate::document::spdx::convert),
        ];
        assert_eq!(
            cases.len(),
            TEST_REPORT_FORMATS.len() + BUILD_REPORT_FORMATS.len()
        );
        for (fixture, format, direct) in cases {
            assert_dispatch_matches_converter(fixture, format, direct);
        }

        // The same converters are reached from the whole file names, from
        // the `test-*.xml` rule and from the other spellings.
        let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
        let directory = tempfile::tempdir().unwrap();
        let renamed: [(&str, &str, SourceFormat, ConvertFn); 9] = [
            (
                "sample.junit.xml",
                "junit.xml",
                Junit,
                crate::document::junit::convert,
            ),
            (
                "sample.junit.xml",
                "TEST-com.example.AppTest.xml",
                Junit,
                crate::document::junit::convert,
            ),
            (
                "sample.jacoco.xml",
                "jacoco.xml",
                Coverage,
                crate::document::coverage::convert,
            ),
            (
                "sample.cobertura.xml",
                "coverage.xml",
                Coverage,
                crate::document::coverage::convert,
            ),
            (
                "sample.lcov.info",
                "lcov.info",
                Lcov,
                crate::document::lcov::convert,
            ),
            (
                "sample.tfplan.json",
                "tfplan.json",
                TerraformPlan,
                crate::document::terraform::convert,
            ),
            (
                "sample.cdx.xml",
                "bom.xml",
                CycloneDx,
                crate::document::cyclonedx::convert,
            ),
            ("sample.spdx", "spdx", Spdx, crate::document::spdx::convert),
            (
                "sample.spdx.json",
                "sbom.spdx.json",
                Spdx,
                crate::document::spdx::convert,
            ),
        ];
        for (fixture, name, format, direct) in renamed {
            let path = directory.path().join(name);
            fs::copy(fixtures.join(fixture), &path).unwrap();
            assert_dispatch_matches_converter_at(&path, format, direct);
        }
    }

    #[test]
    fn annotation_and_subtitle_descriptors_keep_their_names_order_and_file_names() {
        use SourceFormat::*;

        let rows = |family: &'static [FormatSpec]| -> Vec<(SourceFormat, &str, &[&str], &[&str])> {
            family
                .iter()
                .map(|spec| {
                    assert!(spec.file_names.is_empty());
                    (spec.format, spec.name, spec.suffixes, spec.extensions)
                })
                .collect()
        };
        let annotations: [(SourceFormat, &str, &[&str], &[&str]); 4] = [
            (Gff3, "GFF3", &[], &["gff", "gff3"]),
            (Gtf, "GTF", &[], &["gtf"]),
            (
                Bed,
                "BED",
                &[],
                &["bed", "bed3", "bed4", "bed5", "bed6", "bed9", "bed12"],
            ),
            (BedGraph, "BEDGRAPH", &[], &["bedgraph", "bg"]),
        ];
        assert_eq!(rows(GENOME_ANNOTATION_FORMATS), annotations);
        let subtitles: [(SourceFormat, &str, &[&str], &[&str]); 3] = [
            (Srt, "SRT", &[], &["srt"]),
            (Vtt, "VTT", &[], &["vtt"]),
            (Ass, "ASS", &[], &["ass", "ssa"]),
        ];
        assert_eq!(rows(SUBTITLE_FORMATS), subtitles);

        // The extension alone decides, whatever the file holds; file-name
        // endings and plain-text names are still tried first.
        let directory = tempfile::tempdir().unwrap();
        let gtf = b"chr1\tsrc\texon\t1\t9\t.\t+\t.\tgene_id \"g\"; transcript_id \"t\";\n";
        let cases: [(&str, &[u8], SourceFormat); 20] = [
            ("genes.gff", gtf, Gff3),
            ("GENES.GFF3", b"", Gff3),
            ("genes.gtf", b"{}", Gtf),
            ("peaks.bed", gtf, Bed),
            ("peaks.bed3", b"", Bed),
            ("peaks.bed4", b"", Bed),
            ("peaks.bed5", b"", Bed),
            ("peaks.bed6", b"", Bed),
            ("peaks.bed9", b"", Bed),
            ("peaks.BED12", b"", Bed),
            ("signal.bedgraph", gtf, BedGraph),
            ("signal.bg", b"", BedGraph),
            ("talk.srt", gtf, Srt),
            ("talk.VTT", b"", Vtt),
            ("talk.ass", b"", Ass),
            ("talk.ssa", gtf, Ass),
            ("talk.srt.sbml", b"", Sbml),
            ("talk.schema.json.srt", b"", Srt),
            ("genes.gtf.txt", gtf, Text),
            ("genes.gtf.json", b"{}", Json),
        ];
        for (name, body, format) in cases {
            let path = directory.path().join(name);
            fs::write(&path, body).unwrap();
            assert_eq!(SourceFormat::detect(&path).unwrap(), format, "{name}");
        }
    }

    #[test]
    fn annotation_and_subtitle_descriptors_convert_like_their_converters() {
        use crate::document::bed::BedFormat;
        use crate::document::gff::FeatureFormat;
        use crate::document::subtitle::SubtitleKind;
        use SourceFormat::*;

        // Each descriptor passes its converter the argument the hand-written
        // arm passed: the direct calls below are those arms.
        let cases: [(&str, SourceFormat, ConvertFn); 6] = [
            ("sample.gff3", Gff3, |input, options, sink| {
                crate::document::gff::convert(input, options, sink, FeatureFormat::Gff3)
            }),
            ("sample.gtf", Gtf, |input, options, sink| {
                crate::document::gff::convert(input, options, sink, FeatureFormat::Gtf)
            }),
            ("sample.bed", Bed, |input, options, sink| {
                crate::document::bed::convert(input, options, sink, BedFormat::Bed)
            }),
            ("sample.bedgraph", BedGraph, |input, options, sink| {
                crate::document::bed::convert(input, options, sink, BedFormat::BedGraph)
            }),
            ("sample.srt", Srt, |input, options, sink| {
                crate::document::subtitle::convert(input, options, sink, SubtitleKind::Srt)
            }),
            ("sample.vtt", Vtt, |input, options, sink| {
                crate::document::subtitle::convert(input, options, sink, SubtitleKind::Vtt)
            }),
        ];
        for (fixture, format, direct) in cases {
            assert_dispatch_matches_converter(fixture, format, direct);
        }

        // The repository has no ASS fixture; a small synthetic file stands
        // in, under both of its extensions.
        let directory = tempfile::tempdir().unwrap();
        let ass = "[Script Info]\nScriptType: v4.00+\n\n[Events]\n\
            Format: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\n\
            Dialogue: 0,0:00:01.00,0:00:02.50,Default,,0,0,0,,Hello\n";
        for name in ["talk.ass", "talk.ssa"] {
            let path = directory.path().join(name);
            fs::write(&path, ass).unwrap();
            assert_dispatch_matches_converter_at(&path, Ass, |input, options, sink| {
                crate::document::subtitle::convert(input, options, sink, SubtitleKind::Ass)
            });
        }
        assert_eq!(
            cases.len() + 1,
            GENOME_ANNOTATION_FORMATS.len() + SUBTITLE_FORMATS.len()
        );

        // A converter given the other format of its pair reads the file
        // differently, so the comparison above does tell the arguments
        // apart.
        let pages_of = |fixture: &str, convert: ConvertFn| {
            let input = Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("tests/fixtures")
                .join(fixture);
            let mut pages = Vec::new();
            let mut sink = FnPageConsumer(|page: Page| {
                pages.push(page);
                Ok(())
            });
            let warnings = convert(&input, &ConvertOptions::default(), &mut sink).ok();
            (pages, warnings)
        };
        assert_ne!(
            pages_of("sample.gtf", |input, options, sink| {
                crate::document::gff::convert(input, options, sink, FeatureFormat::Gtf)
            }),
            pages_of("sample.gtf", |input, options, sink| {
                crate::document::gff::convert(input, options, sink, FeatureFormat::Gff3)
            })
        );
        assert_ne!(
            pages_of("sample.bedgraph", |input, options, sink| {
                crate::document::bed::convert(input, options, sink, BedFormat::BedGraph)
            }),
            pages_of("sample.bedgraph", |input, options, sink| {
                crate::document::bed::convert(input, options, sink, BedFormat::Bed)
            })
        );
        assert_ne!(
            pages_of("sample.vtt", |input, options, sink| {
                crate::document::subtitle::convert(input, options, sink, SubtitleKind::Vtt)
            }),
            pages_of("sample.vtt", |input, options, sink| {
                crate::document::subtitle::convert(input, options, sink, SubtitleKind::Srt)
            })
        );
    }

    /// What the hand-written extension arms of [`SourceFormat::detect`] gave
    /// a file with the lower-case `extension` and this `prefix` before the
    /// arms became [`EXTENSION_CONTENT_RULES`], copied from them: `None`
    /// for an extension they did not decide, `Some(None)` where they left
    /// the file to content sniffing.
    fn hand_written_content_choice(extension: &str, prefix: &[u8]) -> Option<Option<SourceFormat>> {
        use SourceFormat::*;

        Some(match extension {
            "geojson" => Some(
                if crate::geospatial::geojson_seq::looks_like_rfc8142_prefix(prefix) {
                    GeoJsonSeq
                } else {
                    GeoJson
                },
            ),
            "rss" | "atom" | "georss" => Some(
                if crate::geospatial::georss::looks_like_georss_prefix(prefix) {
                    GeoRss
                } else {
                    Feed
                },
            ),
            "gml" => Some(if crate::document::citygml::looks_like_prefix(prefix) {
                CityGml
            } else if crate::document::gml_graph::looks_like_prefix(prefix) {
                GraphGml
            } else {
                Gml
            }),
            "info" | "lcov" => crate::document::lcov::looks_like_prefix(prefix).then_some(Lcov),
            "vcf" => Some(if crate::document::vcf::looks_like_prefix(prefix) {
                Vcf
            } else {
                Vcard
            }),
            "sch" => {
                if crate::cad::kicad_sch::looks_like_prefix(prefix) {
                    Some(KicadSchLegacy)
                } else if crate::cad::eagle::looks_like_prefix(prefix) {
                    Some(EagleSch)
                } else {
                    None
                }
            }
            "geo" => crate::cad::simulation::looks_like_ensight_prefix(prefix).then_some(Ensight),
            "dat" => {
                if crate::document::uniprot::looks_like_prefix(prefix) {
                    Some(Uniprot)
                } else if crate::cad::simulation::looks_like_tecplot_prefix(prefix) {
                    Some(Tecplot)
                } else {
                    None
                }
            }
            "e" => crate::document::netcdf::looks_like_prefix(prefix).then_some(Exodus),
            "key" => Some(if prefix.starts_with(b"PK\x03\x04") {
                Iwork
            } else {
                LsDyna
            }),
            "ifc" => Some(if crate::cad::ifc::looks_like_ifcxml_prefix(prefix) {
                IfcXml
            } else {
                Ifc
            }),
            "asc" => Some(
                if crate::geospatial::ascii_grid::looks_like_prefix(prefix) {
                    EsriAsciiGrid
                } else if crate::cad::ltspice::looks_like_prefix(prefix) {
                    LtspiceAsc
                } else {
                    Asciidoc
                },
            ),
            "nc" => Some(if crate::document::netcdf::looks_like_prefix(prefix) {
                Netcdf
            } else {
                Gcode
            }),
            _ => return None,
        })
    }

    #[test]
    fn extension_content_rules_keep_their_order_and_pick_what_the_arms_picked() {
        use SourceFormat::*;

        type Row = (
            &'static [&'static str],
            Vec<SourceFormat>,
            Option<SourceFormat>,
        );
        let table: Vec<Row> = EXTENSION_CONTENT_RULES
            .iter()
            .map(|rule| {
                (
                    rule.extensions,
                    rule.checks.iter().map(|&(_, format)| format).collect(),
                    rule.otherwise,
                )
            })
            .collect();
        let expected: [Row; 13] = [
            (&["geojson"], vec![GeoJsonSeq], Some(GeoJson)),
            (&["rss", "atom", "georss"], vec![GeoRss], Some(Feed)),
            (&["gml"], vec![CityGml, GraphGml], Some(Gml)),
            (&["info", "lcov"], vec![Lcov], None),
            (&["vcf"], vec![Vcf], Some(Vcard)),
            (&["sch"], vec![KicadSchLegacy, EagleSch], None),
            (&["geo"], vec![Ensight], None),
            (&["dat"], vec![Uniprot, Tecplot], None),
            (&["e"], vec![Exodus], None),
            (&["key"], vec![Iwork], Some(LsDyna)),
            (&["ifc"], vec![IfcXml], Some(Ifc)),
            (&["asc"], vec![EsriAsciiGrid, LtspiceAsc], Some(Asciidoc)),
            (&["nc"], vec![Netcdf], Some(Gcode)),
        ];
        assert_eq!(table, expected);

        // No extension is decided twice: not by two rules, and not by a
        // rule and a descriptor.
        let mut extensions = Vec::new();
        for rule in EXTENSION_CONTENT_RULES {
            for extension in rule.extensions {
                assert_eq!(extension.to_ascii_lowercase(), *extension);
                assert!(!extensions.contains(extension), "{extension}");
                assert_eq!(format_of_extension(extension), None, "{extension}");
                extensions.push(*extension);
            }
        }

        // Every rule gives every one of these files the format its
        // hand-written arm gave it: the repository's fixtures for the
        // formats involved, and files that pass no check.
        let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
        let mut bodies: Vec<(String, Vec<u8>)> = [
            "sample.geojson",
            "sample.geojsons",
            "sample.rss",
            "sample.atom",
            "sample.georss",
            "sample.gml",
            "sample_graph.gml",
            "sample.citygml",
            "sample.lcov.info",
            "contact.vcf",
            "legacy_contact_21.vcf",
            "sample_variants.vcf",
            "sample_legacy.sch",
            "sample_eagle.sch",
            "sample_ensight.geo",
            "sample_uniprot.dat",
            "sample_tecplot.dat",
            "sample.exo",
            "sample.key",
            "sample.ifc",
            "sample_ifcxml.ifcxml",
            "sample_elevation.asc",
            "sample_ltspice.asc",
            "sample_netcdf.nc",
            "sample_netcdf_cdf2.nc",
        ]
        .iter()
        .map(|name| (name.to_string(), fs::read(fixtures.join(name)).unwrap()))
        .collect();
        bodies.push(("empty".into(), Vec::new()));
        bodies.push(("json".into(), b"{}".to_vec()));
        bodies.push(("text".into(), b"plain words\n".to_vec()));

        let directory = tempfile::tempdir().unwrap();
        let mut picked = Vec::new();
        for extension in &extensions {
            for (label, body) in &bodies {
                for name in [
                    format!("input.{extension}"),
                    format!("INPUT.{}", extension.to_ascii_uppercase()),
                ] {
                    let path = directory.path().join(&name);
                    fs::write(&path, body).unwrap();
                    let prefix = read_format_prefix(&path).unwrap();
                    // Where the arm fell through, content sniffing decides
                    // or reports that it cannot.
                    let expected = match hand_written_content_choice(extension, &prefix).unwrap() {
                        Some(format) => Ok(format),
                        None => SourceFormat::detect_from_content(&path)
                            .map_err(|error| error.to_string()),
                    };
                    assert_eq!(
                        SourceFormat::detect(&path).map_err(|error| error.to_string()),
                        expected,
                        "{name} holding {label}"
                    );
                    let Ok(expected) = expected else {
                        continue;
                    };
                    if !picked.contains(&expected) {
                        picked.push(expected);
                    }
                }
            }
        }
        // The files reach every outcome of every rule.
        for format in [
            GeoJsonSeq,
            GeoJson,
            GeoRss,
            Feed,
            CityGml,
            GraphGml,
            Gml,
            Lcov,
            Vcf,
            Vcard,
            KicadSchLegacy,
            EagleSch,
            Ensight,
            Uniprot,
            Tecplot,
            Exodus,
            Iwork,
            LsDyna,
            IfcXml,
            Ifc,
            EsriAsciiGrid,
            LtspiceAsc,
            Asciidoc,
            Netcdf,
            Gcode,
        ] {
            assert!(picked.contains(&format), "{format}");
        }

        // The file is read only for an extension that a rule decides, and a
        // file that cannot be read is an error there, as it was.
        let missing = Path::new("no-such-directory");
        for extension in &extensions {
            assert!(SourceFormat::detect(&missing.join(format!("input.{extension}"))).is_err());
        }
        assert_eq!(
            format_of_extension_and_content("vcard", &missing.join("input.vcard")).unwrap(),
            None
        );
        assert_eq!(
            SourceFormat::detect(&missing.join("input.vcard")).unwrap(),
            Vcard
        );

        // File-name endings and plain-text names still decide before the
        // content is looked at.
        let cases: [(&str, &[u8], SourceFormat); 6] = [
            ("town.citygml.gml", b"", CityGml),
            ("unit.lcov.info", b"", Lcov),
            ("lcov.info", b"", Lcov),
            ("places.geojson.txt", b"{}", Text),
            ("places.geojsonl", b"{}", GeoJsonSeq),
            ("places.GeoJSON-Seq", b"", GeoJsonSeq),
        ];
        for (name, body, format) in cases {
            let path = directory.path().join(name);
            fs::write(&path, body).unwrap();
            assert_eq!(SourceFormat::detect(&path).unwrap(), format, "{name}");
        }
    }

    #[test]
    fn shared_extension_descriptors_keep_their_names_and_convert_like_their_converters() {
        use SourceFormat::*;

        type Row = (
            SourceFormat,
            &'static str,
            &'static [&'static str],
            &'static [&'static str],
            &'static [&'static str],
        );

        let table: Vec<Row> = SHARED_EXTENSION_FORMATS
            .iter()
            .map(|spec| {
                (
                    spec.format,
                    spec.name,
                    spec.file_names,
                    spec.suffixes,
                    spec.extensions,
                )
            })
            .collect();
        let expected: [Row; 8] = [
            (GeoJson, "GEOJSON", &[], &[], &[]),
            (
                GeoJsonSeq,
                "GEOJSONSEQ",
                &[],
                &[],
                &["geojsons", "geojsonseq", "geojson-seq", "geojsonl"],
            ),
            (GeoRss, "GEORSS", &[], &[], &[]),
            (Feed, "FEED", &[], &[], &[]),
            (Gml, "GML", &[], &[], &[]),
            (GraphGml, "GRAPH GML", &[], &[], &[]),
            (Vcard, "VCARD", &[], &[], &["vcard"]),
            (Vcf, "VCF", &[], &[], &[]),
        ];
        assert_eq!(table, expected);

        let cases: [(&str, SourceFormat, ConvertFn); 10] = [
            (
                "sample.geojson",
                GeoJson,
                crate::geospatial::geojson::convert,
            ),
            (
                "sample.geojsons",
                GeoJsonSeq,
                crate::geospatial::geojson_seq::convert,
            ),
            ("sample.georss", GeoRss, crate::geospatial::georss::convert),
            ("sample.rss", Feed, crate::document::feed::convert),
            ("sample.atom", Feed, crate::document::feed::convert),
            ("sample.gml", Gml, crate::geospatial::gml::convert),
            (
                "sample_graph.gml",
                GraphGml,
                crate::document::gml_graph::convert,
            ),
            ("contact.vcf", Vcard, crate::document::vcard::convert),
            (
                "legacy_contact_21.vcf",
                Vcard,
                crate::document::vcard::convert,
            ),
            ("sample_variants.vcf", Vcf, crate::document::vcf::convert),
        ];
        for spec in SHARED_EXTENSION_FORMATS {
            assert!(
                cases.iter().any(|(_, format, _)| *format == spec.format),
                "{}",
                spec.format
            );
        }
        for (fixture, format, direct) in cases {
            assert_dispatch_matches_converter(fixture, format, direct);
        }
    }

    #[test]
    fn leading_file_name_checks_pick_the_format_they_picked_before_the_registry() {
        // Some of the leading checks are tried in a different order now that
        // their formats are grouped into families. Every name that ends with
        // one of their endings, alone or after another of their endings,
        // still gets the format the checks gave it in their written order.
        // None of these names needs the file: the name alone decides.
        let endings: Vec<&str> = LEADING_FILE_NAME_CHECKS
            .iter()
            .flat_map(|(_, endings)| endings.iter().copied())
            .collect();
        let directory = Path::new("no-such-directory");
        for last in &endings {
            let name = format!("input{last}");
            assert_eq!(
                SourceFormat::detect(&directory.join(&name)).ok(),
                leading_file_name_format(&name),
                "{name}"
            );
            let upper = name.to_ascii_uppercase();
            assert_eq!(
                SourceFormat::detect(&directory.join(&upper)).ok(),
                leading_file_name_format(&upper),
                "{upper}"
            );
            for first in &endings {
                let name = format!("input{first}{last}");
                assert_eq!(
                    SourceFormat::detect(&directory.join(&name)).ok(),
                    leading_file_name_format(&name),
                    "{name}"
                );
            }
        }
    }

    #[test]
    fn systems_biology_descriptors_convert_like_their_converters() {
        use SourceFormat::*;

        let cases: [(&str, SourceFormat, ConvertFn); 7] = [
            ("sample.sbml", Sbml, crate::document::sbml::convert),
            ("sample.cellml", Cellml, crate::document::cellml::convert),
            ("sample.sedml", Sedml, crate::document::sedml::convert),
            ("sample.sbgnml", Sbgnml, crate::document::sbgnml::convert),
            ("sample.omex", Omex, crate::document::omex::convert),
            ("sample.nml", Neuroml, crate::document::neuroml::convert),
            (
                "sample.biopax.xml",
                Biopax,
                crate::document::biopax::convert,
            ),
        ];
        assert_eq!(cases.len(), SYSTEMS_BIOLOGY_FORMATS.len());
        for (fixture, format, direct) in cases {
            assert_dispatch_matches_converter(fixture, format, direct);
        }
    }

    #[test]
    fn graphql_and_openscad_sniffers_ignore_lookalike_text() {
        assert!(crate::document::graphql::looks_like_prefix(
            b"type Query {\n  hello: String\n}\n"
        ));
        assert!(crate::document::graphql::looks_like_prefix(
            b"scalar DateTime\n"
        ));
        assert!(!crate::document::graphql::looks_like_prefix(
            b"FORMAT\ntype: ensight gold\nVARIABLE\nscalar per node: 1 t t\n"
        ));
        assert!(!crate::document::graphql::looks_like_prefix(
            b"@startuml\ninterface AuthGateway\n@enduml\n"
        ));
        assert!(crate::document::openscad::looks_like_prefix(
            b"translate([1, 0, 0]) cube(2);\n"
        ));
        assert!(!crate::document::openscad::looks_like_prefix(
            b"<svg xmlns=\"http://www.w3.org/2000/svg\"><g transform=\"rotate(5)\"/>;</svg>"
        ));
    }

    #[cfg(all(not(feature = "mail"), not(target_arch = "wasm32")))]
    #[test]
    fn mail_formats_without_the_mail_feature_say_which_feature_is_missing() {
        let directory = tempfile::tempdir().unwrap();
        let input = directory.path().join("note.eml");
        fs::write(
            &input,
            b"From: a@example.test\r\nSubject: Hi\r\n\r\nHello\r\n",
        )
        .unwrap();
        assert_eq!(SourceFormat::detect(&input).unwrap(), SourceFormat::Eml);
        let error = convert_path(
            &input,
            directory.path().join("out"),
            &ConvertOptions::default(),
        )
        .unwrap_err()
        .to_string();
        assert!(error.contains("`mail` feature"), "{error}");
    }

    #[cfg(all(not(feature = "dicom"), not(target_arch = "wasm32")))]
    #[test]
    fn dicom_without_the_dicom_feature_says_which_feature_is_missing() {
        let directory = tempfile::tempdir().unwrap();
        let input = directory.path().join("scan");
        let mut bytes = vec![0; 128];
        bytes.extend_from_slice(b"DICM");
        bytes.extend_from_slice(&[0; 64]);
        fs::write(&input, &bytes).unwrap();
        assert_eq!(SourceFormat::detect(&input).unwrap(), SourceFormat::Dicom);
        let error = convert_path(
            &input,
            directory.path().join("out"),
            &ConvertOptions::default(),
        )
        .unwrap_err()
        .to_string();
        assert!(error.contains("`dicom` feature"), "{error}");
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn detects_geo_package_sqlite_header_without_filename_extension() {
        let mut prefix = vec![0; 72];
        prefix[..16].copy_from_slice(b"SQLite format 3\0");
        assert!(looks_like_sqlite_prefix(&prefix));
        prefix[68..72].copy_from_slice(b"GPKG");
        assert!(looks_like_geopackage_prefix(&prefix));
        prefix[68..72].copy_from_slice(b"SQLT");
        assert!(!looks_like_geopackage_prefix(&prefix));
        assert!(looks_like_sqlite_prefix(&prefix));
        assert!(!looks_like_sqlite_prefix(b"SQLite format 2\0"));
    }

    #[cfg(all(not(feature = "sqlite"), not(target_arch = "wasm32")))]
    #[test]
    fn sqlite_and_geopackage_without_the_sqlite_feature_say_which_feature_is_missing() {
        let directory = tempfile::tempdir().unwrap();
        let mut database = vec![0; 100];
        database[..16].copy_from_slice(b"SQLite format 3\0");
        let mut geopackage = database.clone();
        geopackage[68..72].copy_from_slice(b"GPKG");
        for (name, bytes, format) in [
            ("table.db", &database, SourceFormat::Sqlite),
            ("table", &database, SourceFormat::Sqlite),
            ("map.gpkg", &geopackage, SourceFormat::Geopackage),
            ("map", &geopackage, SourceFormat::Geopackage),
        ] {
            let input = directory.path().join(name);
            fs::write(&input, bytes).unwrap();
            assert_eq!(SourceFormat::detect(&input).unwrap(), format, "{name}");
            let error = convert_path(
                &input,
                directory.path().join("out"),
                &ConvertOptions::default(),
            )
            .unwrap_err()
            .to_string();
            assert!(error.contains("`sqlite` feature"), "{name}: {error}");
        }
    }

    #[cfg(all(not(feature = "pointcloud"), not(target_arch = "wasm32")))]
    #[test]
    fn point_clouds_without_the_pointcloud_feature_say_which_feature_is_missing() {
        let directory = tempfile::tempdir().unwrap();
        for (name, bytes, format) in [
            ("scan.las", &b"LASF"[..], SourceFormat::Las),
            ("scan", &b"ASTM-E57\0"[..], SourceFormat::E57),
        ] {
            let input = directory.path().join(name);
            fs::write(&input, bytes).unwrap();
            assert_eq!(SourceFormat::detect(&input).unwrap(), format);
            let error = convert_path(
                &input,
                directory.path().join("out"),
                &ConvertOptions::default(),
            )
            .unwrap_err()
            .to_string();
            assert!(error.contains("`pointcloud` feature"), "{error}");
        }
    }

    /// Checks that each extension selects the format its arm in the
    /// extension `match` of [`SourceFormat::detect`] selected before the
    /// format moved into a descriptor, whatever the file holds and in any
    /// letter case, and that no other descriptor lists the extension.
    fn assert_extensions_select_like_their_arms(arms: &[(&[&str], SourceFormat)]) {
        let directory = tempfile::tempdir().unwrap();
        for (extensions, format) in arms {
            for extension in *extensions {
                let listed = FORMAT_FAMILIES
                    .iter()
                    .flat_map(|family| family.iter())
                    .filter(|spec| spec.extensions.contains(extension))
                    .map(|spec| spec.format)
                    .collect::<Vec<_>>();
                assert_eq!(listed, [*format], "{extension}");
                assert!(
                    !EXTENSION_CONTENT_RULES
                        .iter()
                        .any(|rule| rule.extensions.contains(extension)),
                    "{extension}"
                );
                for (name, body) in [
                    (format!("input.{extension}"), &b"{}"[..]),
                    (format!("INPUT.{}", extension.to_ascii_uppercase()), b""),
                    (format!("input.sbml.{extension}"), b"<sbml/>"),
                ] {
                    let path = directory.path().join(&name);
                    fs::write(&path, body).unwrap();
                    assert_eq!(SourceFormat::detect(&path).unwrap(), *format, "{name}");
                }
            }
        }
    }

    #[test]
    fn office_document_descriptors_keep_their_names_order_and_extensions() {
        use SourceFormat::*;

        let table: Vec<(SourceFormat, &str, &[&str], &[&str])> = OFFICE_DOCUMENT_FORMATS
            .iter()
            .map(|spec| (spec.format, spec.name, spec.suffixes, spec.file_names))
            .collect();
        let expected: [(SourceFormat, &str, &[&str], &[&str]); 11] = [
            (Pptx, "PPTX", &[], &[]),
            (Ppt, "PPT", &[], &[]),
            (Xlsx, "XLSX", &[], &[]),
            (Xlsb, "XLSB", &[], &[]),
            (Xls, "XLS", &[], &[]),
            (Access, "ACCESS", &[], &[]),
            (Docx, "DOCX", &[], &[]),
            (Doc, "DOC", &[], &[]),
            (Rtf, "RTF", &[], &[]),
            (Hwpx, "HWPX", &[], &[]),
            (Iwork, "IWORK", &[], &[]),
        ];
        assert_eq!(table, expected);

        // The arms these formats had in the extension `match`.
        let arms: [(&[&str], SourceFormat); 11] = [
            (&["ppt"], Ppt),
            (
                &[
                    "pptx", "pptm", "potx", "potm", "ppsx", "ppam", "sldx", "sldm",
                ],
                Pptx,
            ),
            (&["xlsx", "xlsm", "xltx", "xltm", "xlam"], Xlsx),
            (&["xlsb"], Xlsb),
            (&["xls", "xlt", "xla"], Xls),
            (
                &[
                    "accdb", "accde", "accdr", "mdb", "mde", "mda", "mdt", "accdt", "ade",
                ],
                Access,
            ),
            (&["doc"], Doc),
            (&["docx", "docm", "dotx", "dotm"], Docx),
            (&["hwpx"], Hwpx),
            (&["pages", "numbers"], Iwork),
            (&["rtf"], Rtf),
        ];
        assert_extensions_select_like_their_arms(&arms);
        let listed: usize = OFFICE_DOCUMENT_FORMATS
            .iter()
            .map(|spec| spec.extensions.len())
            .sum();
        let pinned: usize = arms.iter().map(|(extensions, _)| extensions.len()).sum();
        assert_eq!(listed, pinned);

        // A file-name ending still wins over these extensions, and the
        // extensions whose format the content decides are still decided by
        // the content.
        let directory = tempfile::tempdir().unwrap();
        let cases: [(&str, &[u8], SourceFormat); 6] = [
            ("slides.pptx.sbml", b"", Sbml),
            ("report.docx.xsd", b"", Xsd),
            ("test-book.xlsx.xml", b"", Junit),
            ("graph.dot", b"digraph { a -> b }", Dot),
            ("deck.key", b"*KEYWORD\n", LsDyna),
            ("deck2.key", b"PK\x03\x04", Iwork),
        ];
        for (name, body, format) in cases {
            let path = directory.path().join(name);
            fs::write(&path, body).unwrap();
            assert_eq!(SourceFormat::detect(&path).unwrap(), format, "{name}");
        }
    }

    #[test]
    fn office_document_descriptors_convert_like_their_converters() {
        use SourceFormat::*;

        let cases: [(&str, SourceFormat, ConvertFn); 11] = [
            ("sample_strict.pptx", Pptx, crate::ooxml::pptx::convert),
            (
                "sample_legacy.ppt",
                Ppt,
                crate::document::legacy_ppt::convert,
            ),
            ("xlsx_business.xlsx", Xlsx, crate::ooxml::xlsx::convert),
            ("calamine_date.xlsb", Xlsb, crate::ooxml::xlsb::convert),
            ("legacy_sample.xls", Xls, crate::ooxml::xls::convert),
            ("sample.accdb", Access, crate::document::access::convert),
            ("sample_strict.docx", Docx, crate::ooxml::docx::convert),
            ("sample_legacy.doc", Doc, |input, options, sink| {
                crate::document::legacy_doc::convert(input, options, "doc", sink)
            }),
            ("rtf_image.rtf", Rtf, crate::document::rtf::convert),
            ("sample.hwpx", Hwpx, crate::document::hwpx::convert),
            ("sample.pages", Iwork, crate::document::iwork::convert),
        ];
        assert_eq!(cases.len(), OFFICE_DOCUMENT_FORMATS.len());
        for (fixture, format, direct) in cases {
            assert_dispatch_matches_converter(fixture, format, direct);
        }
    }

    /// Checks that the converter dispatch gives a file named `name` that
    /// holds `body` the pages and warnings that `direct` gives it.
    fn assert_dispatch_matches_converter_for(
        name: &str,
        body: &[u8],
        format: SourceFormat,
        direct: ConvertFn,
    ) {
        let directory = tempfile::tempdir().unwrap();
        let input = directory.path().join(name);
        fs::write(&input, body).unwrap();
        assert_dispatch_matches_converter_at(&input, format, direct);
    }

    #[test]
    fn open_document_descriptors_keep_their_names_order_and_extensions() {
        use SourceFormat::*;

        let table: Vec<(SourceFormat, &str, &[&str], &[&str])> = OPEN_DOCUMENT_FORMATS
            .iter()
            .map(|spec| (spec.format, spec.name, spec.suffixes, spec.file_names))
            .collect();
        let expected: [(SourceFormat, &str, &[&str], &[&str]); 5] = [
            (Odt, "ODT", &[], &[]),
            (Ods, "ODS", &[], &[]),
            (Odp, "ODP", &[], &[]),
            (Odg, "ODG", &[], &[]),
            (OdfFormula, "ODF", &[], &[]),
        ];
        assert_eq!(table, expected);

        // The arms these formats had in the extension `match`.
        let arms: [(&[&str], SourceFormat); 5] = [
            (&["odt", "ott", "fodt", "sxw", "stw", "sxg"], Odt),
            (&["ods", "ots", "fods", "sxc"], Ods),
            (&["odp", "otp", "fodp", "sxi", "sti"], Odp),
            (&["odg", "otg", "fodg", "sxd", "std"], Odg),
            (&["fodf"], OdfFormula),
        ];
        assert_extensions_select_like_their_arms(&arms);
        let listed: usize = OPEN_DOCUMENT_FORMATS
            .iter()
            .map(|spec| spec.extensions.len())
            .sum();
        let pinned: usize = arms.iter().map(|(extensions, _)| extensions.len()).sum();
        assert_eq!(listed, pinned);

        // A file-name ending still wins over these extensions, and the
        // extensions whose format the content decides are still decided by
        // the content: `.stc` without a StarOffice package is a Gerber
        // layer, and `.odf` without the formula package is sniffed by its content.
        let directory = tempfile::tempdir().unwrap();
        let cases: [(&str, &[u8], SourceFormat); 5] = [
            ("letter.odt.sbml", b"", Sbml),
            ("sheet.ods.xsd", b"", Xsd),
            ("test-slides.odp.xml", b"", Junit),
            ("layer.stc", b"G04 layer*\n", Gerber),
            ("notes.odf", b"%PDF-1.7\n", Pdf),
        ];
        for (name, body, format) in cases {
            let path = directory.path().join(name);
            fs::write(&path, body).unwrap();
            assert_eq!(SourceFormat::detect(&path).unwrap(), format, "{name}");
        }
    }

    #[test]
    fn open_document_descriptors_convert_like_their_converters() {
        use SourceFormat::*;

        let cases: [(&str, SourceFormat, ConvertFn); 3] = [
            ("odt_image.odt", Odt, crate::document::odt::convert),
            ("ods_image.ods", Ods, crate::document::ods::convert),
            ("odp_image.odp", Odp, crate::document::odp::convert),
        ];
        for (fixture, format, direct) in cases {
            assert_dispatch_matches_converter(fixture, format, direct);
        }

        // No fixture holds a drawing or a formula, so small flat documents
        // stand in for them.
        let drawing = br#"<?xml version="1.0" encoding="UTF-8"?>
<office:document xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0"
 xmlns:draw="urn:oasis:names:tc:opendocument:xmlns:drawing:1.0"
 xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0"
 xmlns:svg="urn:oasis:names:tc:opendocument:xmlns:svg-compatible:1.0"
 office:mimetype="application/vnd.oasis.opendocument.graphics">
 <office:body><office:drawing><draw:page draw:name="page1">
  <draw:rect svg:x="1cm" svg:y="1cm" svg:width="4cm" svg:height="2cm"><text:p>Box</text:p></draw:rect>
 </draw:page></office:drawing></office:body>
</office:document>"#;
        assert_dispatch_matches_converter_for(
            "drawing.fodg",
            drawing,
            Odg,
            crate::document::odg::convert,
        );
        let formula = br#"<?xml version="1.0" encoding="UTF-8"?>
<office:document xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:math="http://www.w3.org/1998/Math/MathML" office:mimetype="application/vnd.oasis.opendocument.formula">
 <office:body><office:formula><math:math><math:mfrac><math:mi>a</math:mi><math:mi>b</math:mi></math:mfrac></math:math></office:formula></office:body>
</office:document>"#;
        assert_dispatch_matches_converter_for(
            "fraction.fodf",
            formula,
            OdfFormula,
            crate::document::odf_formula::convert,
        );
    }

    #[test]
    fn book_and_markup_descriptors_keep_their_names_order_and_extensions() {
        use SourceFormat::*;

        let table: Vec<(SourceFormat, &str, &[&str], &[&str])> = BOOK_AND_MARKUP_FORMATS
            .iter()
            .map(|spec| (spec.format, spec.name, spec.suffixes, spec.file_names))
            .collect();
        let expected: [(SourceFormat, &str, &[&str], &[&str]); 9] = [
            (Epub, "EPUB", &[], &[]),
            (Mobi, "MOBI", &[], &[]),
            (Cbz, "CBZ", &[], &[]),
            (Html, "HTML", &[], &[]),
            (Markdown, "MARKDOWN", &[], &[]),
            (Asciidoc, "ASCIIDOC", &[], &[]),
            (Docbook, "DOCBOOK", &[], &[]),
            (Tex, "TEX", &[], &[]),
            (Text, "TEXT", &[], &[]),
        ];
        assert_eq!(table, expected);

        // The arms these formats had in the extension `match`. Plain text
        // had none: `document::plaintext` selects it.
        let arms: [(&[&str], SourceFormat); 8] = [
            (&["html", "htm", "xhtml"], Html),
            (&["dbk", "docbook"], Docbook),
            (&["cbz"], Cbz),
            (&["epub"], Epub),
            (&["mobi", "prc", "azw"], Mobi),
            (
                &["md", "markdown", "mdown", "mkd", "mkdn", "mdwn", "mdx"],
                Markdown,
            ),
            (&["adoc", "asciidoc"], Asciidoc),
            (&["tex", "latex", "ltx"], Tex),
        ];
        assert_extensions_select_like_their_arms(&arms);
        let listed: usize = BOOK_AND_MARKUP_FORMATS
            .iter()
            .map(|spec| spec.extensions.len())
            .sum();
        let pinned: usize = arms.iter().map(|(extensions, _)| extensions.len()).sum();
        assert_eq!(listed, pinned);

        // A file-name ending still wins over these extensions, plain text
        // is still chosen by `document::plaintext` before any extension,
        // and `.asc` is still decided by its content.
        let directory = tempfile::tempdir().unwrap();
        let cases: [(&str, &[u8], SourceFormat); 9] = [
            ("page.html.sbml", b"", Sbml),
            ("guide.md.xsd", b"", Xsd),
            ("test-page.html.xml", b"", Junit),
            ("memo.txt", b"# not a heading\n", Text),
            ("MEMO.TEXT", b"", Text),
            ("page.html.txt", b"<html></html>", Text),
            ("Makefile", b"all:\n", Text),
            ("notes.md.log", b"", Text),
            ("manual.asc", b"= Title\n\nBody.\n", Asciidoc),
        ];
        for (name, body, format) in cases {
            let path = directory.path().join(name);
            fs::write(&path, body).unwrap();
            assert_eq!(SourceFormat::detect(&path).unwrap(), format, "{name}");
        }
        for extension in crate::document::plaintext::PLAIN_TEXT_EXTENSIONS {
            assert_eq!(format_of_extension(extension), None, "{extension}");
        }
    }

    #[test]
    fn book_and_markup_descriptors_convert_like_their_converters() {
        use SourceFormat::*;
        use std::io::Write as _;

        let cases: [(&str, SourceFormat, ConvertFn); 7] = [
            ("epub_image.epub", Epub, crate::document::epub::convert),
            ("sample.mobi", Mobi, crate::document::mobi::convert),
            ("local_image.html", Html, crate::document::html::convert),
            (
                "markdown_image.md",
                Markdown,
                crate::document::markdown::convert,
            ),
            (
                "asciidoc_image.adoc",
                Asciidoc,
                crate::document::asciidoc::convert,
            ),
            ("sample.docbook", Docbook, crate::document::docbook::convert),
            ("sample_latex.tex", Tex, crate::math::convert),
        ];
        for (fixture, format, direct) in cases {
            assert_dispatch_matches_converter(fixture, format, direct);
        }

        // No fixture is a comic book archive or a plain text file, so small
        // ones are written here.
        let mut page = Vec::new();
        {
            let mut encoder = png::Encoder::new(&mut page, 1, 1);
            encoder.set_color(png::ColorType::Rgb);
            encoder.set_depth(png::BitDepth::Eight);
            let mut writer = encoder.write_header().unwrap();
            writer.write_image_data(&[255, 0, 0]).unwrap();
        }
        let mut archive = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        archive
            .start_file("Page 1.png", zip::write::SimpleFileOptions::default())
            .unwrap();
        archive.write_all(&page).unwrap();
        let comic = archive.finish().unwrap().into_inner();
        assert_dispatch_matches_converter_for(
            "comic.cbz",
            &comic,
            Cbz,
            crate::document::cbz::convert,
        );
        assert_dispatch_matches_converter_for(
            "memo.txt",
            b"# Memo\n\n* kept as written\n",
            Text,
            crate::document::plaintext::convert,
        );
    }

    /// A ZIP archive that holds `parts`, in that order.
    fn zip_archive_of(parts: &[(&str, &[u8])]) -> Vec<u8> {
        use std::io::Write as _;

        let mut archive = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        for (name, bytes) in parts {
            archive
                .start_file(*name, zip::write::SimpleFileOptions::default())
                .unwrap();
            archive.write_all(bytes).unwrap();
        }
        archive.finish().unwrap().into_inner()
    }

    #[test]
    fn pdf_and_print_descriptors_keep_their_names_order_and_file_names() {
        use SourceFormat::*;

        let table: Vec<(SourceFormat, &str, &[&str], &[&str])> = PDF_AND_PRINT_FORMATS
            .iter()
            .map(|spec| (spec.format, spec.name, spec.suffixes, spec.file_names))
            .collect();
        let expected: [(SourceFormat, &str, &[&str], &[&str]); 7] = [
            (Fdf, "FDF", &[".fdf"], &[]),
            (Xfdf, "XFDF", &[".xfdf", ".xfdf.xml"], &[]),
            (Pdf, "PDF", &[], &[]),
            (Xmp, "XMP", &[], &[]),
            (Xdp, "XDP", &[], &[]),
            (Eps, "EPS", &[], &[]),
            (Xps, "XPS", &[], &[]),
        ];
        assert_eq!(table, expected);

        // The arms these formats had in the extension `match`.
        let arms: [(&[&str], SourceFormat); 7] = [
            (&["pdf"], Pdf),
            (&["fdf"], Fdf),
            (&["xfdf"], Xfdf),
            (&["xmp"], Xmp),
            (&["xdp"], Xdp),
            (&["eps", "ps"], Eps),
            (&["xps", "oxps", "dwfx"], Xps),
        ];
        assert_extensions_select_like_their_arms(&arms);
        let listed: usize = PDF_AND_PRINT_FORMATS
            .iter()
            .map(|spec| spec.extensions.len())
            .sum();
        let pinned: usize = arms.iter().map(|(extensions, _)| extensions.len()).sum();
        assert_eq!(listed, pinned);

        // The form data endings keep their place among the file-name
        // checks: the endings before them still win, they still win over
        // the endings after them, and the JUnit rule for `test-*.xml`
        // still comes first. The other formats have no ending, so any
        // ending wins over their extension.
        let directory = tempfile::tempdir().unwrap();
        let cases: [(&str, &[u8], SourceFormat); 12] = [
            ("form.fdf", b"", Fdf),
            ("FORM.XFDF", b"", Xfdf),
            ("form.xfdf.xml", b"<notxfdf/>", Xfdf),
            ("test-form.xfdf.xml", b"", Junit),
            ("form.ead.fdf", b"", Fdf),
            ("form.mods.xfdf", b"", Xfdf),
            ("form.fdf.mods", b"", Mods),
            ("form.xfdf.ead", b"", Ead),
            ("form.fdf.pdf", b"", Pdf),
            ("paper.pdf.fdf", b"%PDF-1.7\n", Fdf),
            ("paper.pdf.sbml", b"%PDF-1.7\n", Sbml),
            ("test-print.xps.xml", b"", Junit),
        ];
        for (name, body, format) in cases {
            let path = directory.path().join(name);
            fs::write(&path, body).unwrap();
            assert_eq!(SourceFormat::detect(&path).unwrap(), format, "{name}");
        }
    }

    #[test]
    fn pdf_and_print_descriptors_convert_like_their_converters() {
        use SourceFormat::*;

        let cases: [(&str, SourceFormat, ConvertFn); 6] = [
            ("sample.fdf", Fdf, crate::document::fdf::convert),
            ("sample.xfdf", Xfdf, crate::document::xfdf::convert),
            ("sample_browser.pdf", Pdf, crate::pdf::convert),
            ("sample.xmp", Xmp, crate::document::xmp::convert),
            ("sample.xdp", Xdp, crate::document::xdp::convert),
            ("triangle.eps", Eps, crate::document::eps::convert),
        ];
        for (fixture, format, direct) in cases {
            assert_dispatch_matches_converter(fixture, format, direct);
        }

        // No fixture is an XPS package, so a one-page package is written
        // here.
        let package = zip_archive_of(&[
            (
                "_rels/.rels",
                br#"<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.microsoft.com/xps/2005/06/fixedrepresentation" Target="/FixedDocumentSequence.fdseq"/></Relationships>"#,
            ),
            (
                "FixedDocumentSequence.fdseq",
                br#"<FixedDocumentSequence xmlns="http://schemas.microsoft.com/xps/2005/06"><DocumentReference Source="Documents/1/FixedDocument.fdoc"/></FixedDocumentSequence>"#,
            ),
            (
                "Documents/1/FixedDocument.fdoc",
                br#"<FixedDocument xmlns="http://schemas.microsoft.com/xps/2005/06"><PageContent Source="Pages/1.fpage" Width="200" Height="120"/></FixedDocument>"#,
            ),
            (
                "Documents/1/Pages/1.fpage",
                br##"<?xml version="1.0"?><FixedPage xmlns="http://schemas.microsoft.com/xps/2005/06" Width="200" Height="120"><Path Fill="#FFFF0000" Data="F0 M 10,10 L 190,10 190,110 10,110 Z"/></FixedPage>"##,
            ),
        ]);
        assert_dispatch_matches_converter_for(
            "print.xps",
            &package,
            Xps,
            crate::document::xps::convert,
        );
    }

    #[test]
    fn diagram_descriptors_keep_their_names_order_and_extensions() {
        use SourceFormat::*;

        let table: Vec<(SourceFormat, &str, &[&str], &[&str])> = DIAGRAM_FORMATS
            .iter()
            .map(|spec| (spec.format, spec.name, spec.suffixes, spec.file_names))
            .collect();
        let expected: [(SourceFormat, &str, &[&str], &[&str]); 6] = [
            (Dot, "DOT", &[], &[]),
            (Mermaid, "MERMAID", &[], &[]),
            (PlantUml, "PLANTUML", &[], &[]),
            (D2, "D2", &[], &[]),
            (Xmind, "XMIND", &[], &[]),
            (Visio, "VISIO", &[], &[]),
        ];
        assert_eq!(table, expected);

        // The arms these formats had in the extension `match`.
        let arms: [(&[&str], SourceFormat); 7] = [
            (&["vsdx", "vsdm", "vstx", "vstm"], Visio),
            (&["vdx"], Visio),
            (&["gv"], Dot),
            (&["mmd", "mermaid"], Mermaid),
            (&["puml", "plantuml", "iuml", "pu", "wsd"], PlantUml),
            (&["d2"], D2),
            (&["xmind"], Xmind),
        ];
        assert_extensions_select_like_their_arms(&arms);
        let listed: usize = DIAGRAM_FORMATS
            .iter()
            .map(|spec| spec.extensions.len())
            .sum();
        let pinned: usize = arms.iter().map(|(extensions, _)| extensions.len()).sum();
        assert_eq!(listed, pinned);

        // A file-name ending still wins over these extensions, and the
        // extensions whose format the content decides are still decided by
        // the content: `.dot` is Graphviz unless it is a Word template. The
        // older binary Visio files keep their arms in the `match`: `.vsd` is
        // refused unless it is a Compound File Binary document.
        let directory = tempfile::tempdir().unwrap();
        let cases: [(&str, &[u8], SourceFormat); 7] = [
            ("stencil.vss", b"", Vsd),
            ("template.vst", b"", Vsd),
            ("workspace.vsw", b"", Vsd),
            ("flow.mmd.sbml", b"", Sbml),
            ("flow.puml.xsd", b"", Xsd),
            ("test-flow.vdx.xml", b"", Junit),
            ("flow.dot", b"digraph { a -> b }", Dot),
        ];
        for (name, body, format) in cases {
            let path = directory.path().join(name);
            fs::write(&path, body).unwrap();
            assert_eq!(SourceFormat::detect(&path).unwrap(), format, "{name}");
        }
        let not_visio = directory.path().join("drawing.vsd");
        fs::write(&not_visio, b"not a compound file").unwrap();
        let error = SourceFormat::detect(&not_visio).unwrap_err();
        assert!(
            error
                .to_string()
                .contains("not a legacy Visio Compound File Binary document"),
            "{error}"
        );
    }

    #[test]
    fn diagram_descriptors_convert_like_their_converters() {
        use SourceFormat::*;

        // The converter the dispatch chose for a Visio drawing before the
        // format moved into a descriptor.
        fn visio_before_the_registry(
            input: &Path,
            options: &ConvertOptions,
            sink: &mut dyn PageConsumer,
        ) -> Result<Vec<String>> {
            if input
                .extension()
                .and_then(|extension| extension.to_str())
                .is_some_and(|extension| extension.eq_ignore_ascii_case("vdx"))
            {
                crate::document::vdx::convert(input, options, sink)
            } else {
                crate::document::vsdx::convert(input, options, sink)
            }
        }

        assert_dispatch_matches_converter("sample.xmind", Xmind, crate::document::xmind::convert);

        // The other diagrams have no fixture, so small ones are written
        // here.
        let text_cases: [(&str, &[u8], SourceFormat, ConvertFn); 5] = [
            (
                "flow.gv",
                b"digraph { start -> finish }\n",
                Dot,
                crate::diagram::convert,
            ),
            (
                "flow.mmd",
                b"flowchart TD\n  start --> finish\n",
                Mermaid,
                crate::diagram::convert,
            ),
            (
                "flow.puml",
                b"@startuml\nAlice -> Bob: hello\n@enduml\n",
                PlantUml,
                crate::diagram::plantuml::convert,
            ),
            (
                "flow.d2",
                b"start -> finish\n",
                D2,
                crate::diagram::d2::convert,
            ),
            (
                "flow.vdx",
                br##"<?xml version="1.0" encoding="UTF-8"?><VisioDocument xmlns="urn:visio" xml:space="preserve"><Pages><Page ID="2" NameU="Flow"><PageSheet><Cell N="PageWidth" V="4"/><Cell N="PageHeight" V="3"/></PageSheet><Shapes><Shape ID="7" NameU="Process" Type="Shape"><Cell N="PinX" V="2"/><Cell N="PinY" V="1.5"/><Cell N="Width" V="2"/><Cell N="Height" V="1"/><Text>Step</Text></Shape></Shapes></Page></Pages></VisioDocument>"##,
                Visio,
                visio_before_the_registry,
            ),
        ];
        for (name, body, format, direct) in text_cases {
            assert_dispatch_matches_converter_for(name, body, format, direct);
        }

        let rel = "http://schemas.microsoft.com/visio/2010/relationships/";
        let relationships = |kind: &str, target: &str| {
            format!(
                r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="{rel}{kind}" Target="{target}"/></Relationships>"#
            )
        };
        let package = zip_archive_of(&[
            (
                "_rels/.rels",
                relationships("document", "visio/document.xml").as_bytes(),
            ),
            (
                "visio/document.xml",
                br#"<VisioDocument xmlns="http://schemas.microsoft.com/office/visio/2012/main"/>"#,
            ),
            (
                "visio/_rels/document.xml.rels",
                relationships("pages", "pages/pages.xml").as_bytes(),
            ),
            (
                "visio/pages/pages.xml",
                br#"<Pages xmlns="http://schemas.microsoft.com/office/visio/2012/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><Page ID="0" NameU="Main"><PageSheet><Cell N="PageWidth" V="4"/><Cell N="PageHeight" V="4"/></PageSheet><Rel r:id="rId1"/></Page></Pages>"#,
            ),
            (
                "visio/pages/_rels/pages.xml.rels",
                relationships("page", "page1.xml").as_bytes(),
            ),
            (
                "visio/pages/page1.xml",
                br#"<PageContents xmlns="http://schemas.microsoft.com/office/visio/2012/main"><Shapes><Shape ID="1" Type="Shape"><Cell N="PinX" V="2"/><Cell N="PinY" V="2"/><Cell N="Width" V="2"/><Cell N="Height" V="1"/><Text>Step</Text></Shape></Shapes></PageContents>"#,
            ),
        ]);
        assert_dispatch_matches_converter_for(
            "flow.vsdx",
            &package,
            Visio,
            visio_before_the_registry,
        );
    }

    #[test]
    fn image_descriptors_keep_their_names_order_and_extensions() {
        use SourceFormat::*;

        let table: Vec<(SourceFormat, &str, &[&str], &[&str])> = IMAGE_FORMATS
            .iter()
            .map(|spec| (spec.format, spec.name, spec.suffixes, spec.file_names))
            .collect();
        let expected: [(SourceFormat, &str, &[&str], &[&str]); 5] = [
            (Raster, "RASTER", &[], &[]),
            (Tiff, "TIFF", &[], &[]),
            (Svg, "SVG", &[], &[]),
            (Emf, "EMF", &[], &[]),
            (Qr, "QR", &[], &[]),
        ];
        assert_eq!(table, expected);

        // The arms these formats had in the extension `match`.
        let arms: [(&[&str], SourceFormat); 6] = [
            (&["tif", "tiff"], Tiff),
            (&["emf", "wmf"], Emf),
            (&["svgz"], Svg),
            (&["qr", "qrcode"], Qr),
            (
                &[
                    "png", "jpg", "jpeg", "jpe", "jfif", "bmp", "dib", "gif", "webp", "pbm", "pgm",
                    "ppm", "pnm", "pam",
                ],
                Raster,
            ),
            (&["svg"], Svg),
        ];
        assert_extensions_select_like_their_arms(&arms);
        let listed: usize = IMAGE_FORMATS.iter().map(|spec| spec.extensions.len()).sum();
        let pinned: usize = arms.iter().map(|(extensions, _)| extensions.len()).sum();
        assert_eq!(listed, pinned);

        // A file-name ending still wins over these extensions, and JPEG
        // 2000 keeps its arm in the `match`.
        let directory = tempfile::tempdir().unwrap();
        let cases: [(&str, &[u8], SourceFormat); 6] = [
            ("scan.png.sbml", b"", Sbml),
            ("scan.svg.xsd", b"", Xsd),
            ("test-scan.svg.xml", b"", Junit),
            ("diagram.drawio.svg", b"<svg/>", Svg),
            ("scan.jp2", b"", Jpeg2000),
            ("scan.jpx", b"", Jpeg2000),
        ];
        for (name, body, format) in cases {
            let path = directory.path().join(name);
            fs::write(&path, body).unwrap();
            assert_eq!(SourceFormat::detect(&path).unwrap(), format, "{name}");
        }
    }

    #[test]
    fn image_descriptors_convert_like_their_converters() {
        use SourceFormat::*;

        assert_dispatch_matches_converter("sample.gif", Raster, crate::vectorize::convert);
        assert_dispatch_matches_converter("sample_rgb.ppm", Raster, crate::vectorize::convert);

        // No fixture is a plain SVG drawing, a TIFF, a metafile or a QR
        // text file, so small ones are written here.
        assert_dispatch_matches_converter_for(
            "drawing.svg",
            br##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="50" viewBox="0 0 100 50"><rect x="10" y="10" width="80" height="30" fill="#2563eb"/></svg>"##,
            Svg,
            crate::svg::convert,
        );
        let mut tiff_bytes = Vec::new();
        {
            let mut encoder =
                tiff::encoder::TiffEncoder::new(std::io::Cursor::new(&mut tiff_bytes)).unwrap();
            encoder
                .write_image::<tiff::encoder::colortype::Gray8>(2, 2, &[0, 255, 255, 0])
                .unwrap();
        }
        assert_dispatch_matches_converter_for(
            "scan.tif",
            &tiff_bytes,
            Tiff,
            crate::document::tiff::convert,
        );

        let words = |values: &[i32]| {
            values
                .iter()
                .flat_map(|value| value.to_le_bytes())
                .collect::<Vec<u8>>()
        };
        let records = [
            words(&[39, 24, 1, 0, 0x0000_00FF, 0]),
            words(&[37, 12, 1]),
            words(&[43, 24, 10, 10, 190, 90]),
            words(&[14, 20, 0, 16, 20]),
        ]
        .concat();
        let mut metafile = words(&[1, 88, 0, 0, 200, 100, 0, 0, 5292, 2646]);
        metafile.extend(words(&[0x464D_4520, 0x10000, 88 + records.len() as i32, 5]));
        metafile.extend([2, 0, 0, 0]);
        metafile.extend(words(&[0, 0, 0, 1024, 768, 270, 203]));
        assert_eq!(metafile.len(), 88);
        metafile.extend(records);
        assert_dispatch_matches_converter_for(
            "rectangle.emf",
            &metafile,
            Emf,
            crate::metafile::convert,
        );

        assert_dispatch_matches_converter_for(
            "link.qr",
            b"https://example.com/svg-hub",
            Qr,
            crate::qr::convert,
        );
    }

    #[test]
    fn data_document_descriptors_keep_their_names_order_and_extensions() {
        use SourceFormat::*;

        let table: Vec<(SourceFormat, &str, &[&str], &[&str])> = DATA_DOCUMENT_FORMATS
            .iter()
            .map(|spec| (spec.format, spec.name, spec.suffixes, spec.file_names))
            .collect();
        let expected: [(SourceFormat, &str, &[&str], &[&str]); 13] = [
            (Csv, "CSV", &[], &[]),
            (Json, "JSON", &[], &[]),
            (JsonSeq, "JSONSEQ", &[], &[]),
            (Yaml, "YAML", &[], &[]),
            (Xml, "XML", &[], &[]),
            (Spreadsheetml, "SPREADSHEETML", &[], &[]),
            (ProjectXml, "MS PROJECT XML", &[], &[]),
            (Reqif, "REQIF", &[], &[]),
            (Uniprot, "UNIPROT", &[], &[]),
            (Har, "HAR", &[], &[]),
            (Wacz, "WACZ", &[], &[]),
            (Jupyter, "JUPYTER", &[], &[]),
            (GithubActions, "GITHUB-ACTIONS", &[], &[]),
        ];
        assert_eq!(table, expected);

        // The arms these formats had in the extension `match`. JSON, YAML,
        // XML and GitHub Actions had none of their own.
        let arms: [(&[&str], SourceFormat); 9] = [
            (&["wacz"], Wacz),
            (&["mspdi"], ProjectXml),
            (&["jsons", "jsonseq", "jsonl"], JsonSeq),
            (&["reqif"], Reqif),
            (&["har"], Har),
            (&["ipynb"], Jupyter),
            (&["spreadsheetml", "xmlss"], Spreadsheetml),
            (&["uniprot", "swissprot"], Uniprot),
            (&["csv", "tsv", "tab"], Csv),
        ];
        assert_extensions_select_like_their_arms(&arms);
        let listed: usize = DATA_DOCUMENT_FORMATS
            .iter()
            .map(|spec| spec.extensions.len())
            .sum();
        let pinned: usize = arms.iter().map(|(extensions, _)| extensions.len()).sum();
        assert_eq!(listed, pinned);
        for extension in ["json", "yaml", "yml", "xml", "dat"] {
            assert_eq!(format_of_extension(extension), None, "{extension}");
        }

        // A file-name ending still wins over these extensions, and the
        // checks that stay in `detect` still decide what they decided:
        // the content of `.json`, `.yaml`, `.xml` and `.dat` files, the
        // `.reqif.xml` ending and the workflow directory.
        let directory = tempfile::tempdir().unwrap();
        let workflows = directory.path().join(".github").join("workflows");
        fs::create_dir_all(&workflows).unwrap();
        fs::write(workflows.join("build.yml"), b"name: build\n").unwrap();
        fs::write(workflows.join("build.csv"), b"a,b\n").unwrap();
        assert_eq!(
            SourceFormat::detect(&workflows.join("build.yml")).unwrap(),
            GithubActions
        );
        assert_eq!(
            SourceFormat::detect(&workflows.join("build.csv")).unwrap(),
            Csv
        );
        let cases: [(&str, &[u8], SourceFormat); 11] = [
            ("table.csv.sbml", b"", Sbml),
            ("table.csv.xsd", b"", Xsd),
            ("test-table.csv.xml", b"", Junit),
            ("plain.json", b"{\"a\": 1}", Json),
            ("plain.yaml", b"a: 1\n", Yaml),
            ("plain.yml", b"a: 1\n", Yaml),
            (
                "plain.xml",
                b"<?xml version=\"1.0\"?><root><item/></root>",
                Xml,
            ),
            ("needs.reqif.xml", b"<root/>", Reqif),
            ("log.csv.json", b"{}", Json),
            ("records.jsonl.csv", b"{}", Csv),
            ("notebook.ipynb.har", b"", Har),
        ];
        for (name, body, format) in cases {
            let path = directory.path().join(name);
            fs::write(&path, body).unwrap();
            assert_eq!(SourceFormat::detect(&path).unwrap(), format, "{name}");
        }
    }

    #[test]
    fn data_document_descriptors_convert_like_their_converters() {
        use SourceFormat::*;

        let cases: [(&str, SourceFormat, ConvertFn); 10] = [
            ("sample.json", Json, crate::document::json::convert),
            ("sample_config.yaml", Yaml, crate::document::yaml::convert),
            ("sample_config.xml", Xml, crate::document::xml::convert),
            (
                "sample.spreadsheetml",
                Spreadsheetml,
                crate::document::spreadsheetml::convert,
            ),
            (
                "sample.project.xml",
                ProjectXml,
                crate::document::msproject::convert,
            ),
            (
                "sample_requirements.reqif",
                Reqif,
                crate::document::reqif::convert,
            ),
            (
                "sample_uniprot.dat",
                Uniprot,
                crate::document::uniprot::convert,
            ),
            ("sample.har", Har, crate::document::har::convert),
            ("sample.wacz", Wacz, crate::document::wacz::convert),
            (
                "jupyter_attachment.ipynb",
                Jupyter,
                |input, options, sink| {
                    let file = std::fs::File::open(input)?;
                    crate::document::jupyter::convert(file, options, sink)
                },
            ),
        ];
        for (fixture, format, direct) in cases {
            assert_dispatch_matches_converter(fixture, format, direct);
        }
        assert_dispatch_matches_converter(
            "sample.github.workflow.yml",
            GithubActions,
            crate::document::github_actions::convert,
        );

        // No fixture is a CSV table or a JSON text sequence, so small ones
        // are written here.
        assert_dispatch_matches_converter_for(
            "table.csv",
            b"name,count\nalpha,1\nbeta,2\n",
            Csv,
            crate::table::convert,
        );
        assert_dispatch_matches_converter_for(
            "records.jsonl",
            b"{\"name\": \"alpha\"}\n{\"name\": \"beta\"}\n",
            JsonSeq,
            crate::document::json_seq::convert,
        );
    }

    #[test]
    fn product_data_descriptors_keep_their_names_order_and_file_names() {
        use SourceFormat::*;

        let table: Vec<(SourceFormat, &str, &[&str], &[&str])> = PRODUCT_DATA_FORMATS
            .iter()
            .map(|spec| (spec.format, spec.name, spec.suffixes, spec.file_names))
            .collect();
        let expected: [(SourceFormat, &str, &[&str], &[&str]); 13] = [
            (Sat, "SAT", &[".sat"], &[]),
            (Bcfzip, "BCFZIP", &[], &[]),
            (FlatOpc, "FLAT-OPC", &[], &[]),
            (Aasx, "AASX", &[], &[]),
            (PlmXml, "PLMXML", &[], &[]),
            (StepXml, "STEPXML", &[], &[]),
            (Qif, "QIF", &[], &[]),
            (B2mml, "B2MML", &[], &[]),
            (Jdf, "JDF", &[], &[]),
            (ThreeDXml, "3DXML", &[], &[]),
            (Jt, "JT", &[], &[]),
            (Rhino3dm, "3DM", &[], &[]),
            (Dwg, "DWG", &[], &[]),
        ];
        assert_eq!(table, expected);

        // The arms these formats had in the extension `match`. SAT had
        // none: its file-name ending selects it.
        let arms: [(&[&str], SourceFormat); 12] = [
            (&["3dm"], Rhino3dm),
            (&["jt"], Jt),
            (&["3dxml"], ThreeDXml),
            (&["dwg"], Dwg),
            (&["bcfzip"], Bcfzip),
            (&["flatopc", "fopc"], FlatOpc),
            (&["aasx"], Aasx),
            (&["plmxml"], PlmXml),
            (&["stepxml", "stpx"], StepXml),
            (&["qif"], Qif),
            (&["b2mml"], B2mml),
            (&["jdf", "jmf"], Jdf),
        ];
        assert_extensions_select_like_their_arms(&arms);
        let listed: usize = PRODUCT_DATA_FORMATS
            .iter()
            .map(|spec| spec.extensions.len())
            .sum();
        let pinned: usize = arms.iter().map(|(extensions, _)| extensions.len()).sum();
        assert_eq!(listed, pinned);
        assert_eq!(format_of_extension("sat"), None);

        // The SAT ending keeps its place among the file-name checks, and
        // any ending wins over the extensions of the other formats.
        let directory = tempfile::tempdir().unwrap();
        let cases: [(&str, &[u8], SourceFormat); 7] = [
            ("body.sat", b"", Sat),
            ("BODY.SAT", b"{}", Sat),
            ("body.sbml.sat", b"", Sat),
            ("body.xsd.sat", b"", Sat),
            ("body.sat.sbml", b"", Sbml),
            ("body.sat.xsd", b"", Xsd),
            ("drawing.dwg.sat", b"", Sat),
        ];
        for (name, body, format) in cases {
            let path = directory.path().join(name);
            fs::write(&path, body).unwrap();
            assert_eq!(SourceFormat::detect(&path).unwrap(), format, "{name}");
        }
    }

    #[test]
    fn product_data_descriptors_convert_like_their_converters() {
        use SourceFormat::*;

        let cases: [(&str, SourceFormat, ConvertFn); 13] = [
            ("sample.sat", Sat, crate::cad::sat::convert),
            ("sample.bcfzip", Bcfzip, crate::document::bcf::convert),
            ("sample.flatopc", FlatOpc, crate::document::flatopc::convert),
            ("sample.aasx", Aasx, crate::document::aasx::convert),
            ("sample.plmxml", PlmXml, crate::document::plmxml::convert),
            ("sample.stepxml", StepXml, crate::document::stepxml::convert),
            ("sample.qif", Qif, crate::document::qif::convert),
            ("sample.b2mml", B2mml, crate::document::b2mml::convert),
            ("sample.jdf", Jdf, crate::document::jdf::convert),
            (
                "sample.3dxml",
                ThreeDXml,
                crate::document::threedxml::convert,
            ),
            ("sample.jt", Jt, crate::document::jt::convert),
            ("sample.3dm", Rhino3dm, crate::document::rhino3dm::convert),
            ("sample.dwg", Dwg, crate::document::dwg::convert),
        ];
        assert_eq!(cases.len(), PRODUCT_DATA_FORMATS.len());
        for (fixture, format, direct) in cases {
            assert_dispatch_matches_converter(fixture, format, direct);
        }
    }

    #[test]
    fn electronics_design_descriptors_keep_their_names_order_and_extensions() {
        use SourceFormat::*;

        let table: Vec<(SourceFormat, &str, &[&str], &[&str])> = ELECTRONICS_DESIGN_FORMATS
            .iter()
            .map(|spec| (spec.format, spec.name, spec.suffixes, spec.file_names))
            .collect();
        let expected: [(SourceFormat, &str, &[&str], &[&str]); 7] = [
            (Spice, "SPICE", &[], &[]),
            (KicadPcb, "KICAD PCB", &[], &[]),
            (KicadSch, "KICAD SCH", &[], &[]),
            (KicadSchLegacy, "KICAD LEGACY SCH", &[], &[]),
            (EagleSch, "EAGLE SCH", &[], &[]),
            (LtspiceAsc, "LTSPICE ASC", &[], &[]),
            (Ipc2581, "IPC2581", &[], &[]),
        ];
        assert_eq!(table, expected);

        // The arms these formats had in the extension `match`. The older
        // KiCad schematic, the EAGLE schematic and the LTspice schematic
        // had none of their own: `.sch` and `.asc` are decided by content.
        let arms: [(&[&str], SourceFormat); 4] = [
            (&["cir", "sp", "spice", "ckt", "net"], Spice),
            (&["kicad_pcb"], KicadPcb),
            (&["kicad_sch"], KicadSch),
            (&["ipc2581", "ipc-2581", "cvg"], Ipc2581),
        ];
        assert_extensions_select_like_their_arms(&arms);
        let listed: usize = ELECTRONICS_DESIGN_FORMATS
            .iter()
            .map(|spec| spec.extensions.len())
            .sum();
        let pinned: usize = arms.iter().map(|(extensions, _)| extensions.len()).sum();
        assert_eq!(listed, pinned);
        for extension in ["sch", "asc"] {
            assert_eq!(format_of_extension(extension), None, "{extension}");
        }

        // A file-name ending still wins over these extensions, and the
        // content still decides `.sch` and `.asc`.
        let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
        let read = |name: &str| fs::read(fixtures.join(name)).unwrap();
        let directory = tempfile::tempdir().unwrap();
        let cases: [(&str, Vec<u8>, SourceFormat); 8] = [
            ("amp.cir.sbml", Vec::new(), Sbml),
            ("board.kicad_pcb.xsd", Vec::new(), Xsd),
            ("test-board.ipc2581.xml", Vec::new(), Junit),
            ("old.sch", read("sample_legacy.sch"), KicadSchLegacy),
            ("OLD.SCH", read("sample_eagle.sch"), EagleSch),
            ("filter.asc", read("sample_ltspice.asc"), LtspiceAsc),
            ("manual.asc", b"= Title\n\nBody.\n".to_vec(), Asciidoc),
            ("old.sch.json", b"{}".to_vec(), Json),
        ];
        for (name, body, format) in cases {
            let path = directory.path().join(name);
            fs::write(&path, body).unwrap();
            assert_eq!(SourceFormat::detect(&path).unwrap(), format, "{name}");
        }
    }

    #[test]
    fn electronics_design_descriptors_convert_like_their_converters() {
        use SourceFormat::*;

        let cases: [(&str, SourceFormat, ConvertFn); 7] = [
            ("sample.cir", Spice, crate::cad::spice::convert),
            ("sample.kicad_pcb", KicadPcb, crate::cad::kicad::convert),
            (
                "sample.kicad_sch",
                KicadSch,
                crate::cad::kicad_sch_modern::convert,
            ),
            (
                "sample_legacy.sch",
                KicadSchLegacy,
                crate::cad::kicad_sch::convert,
            ),
            ("sample_eagle.sch", EagleSch, crate::cad::eagle::convert),
            (
                "sample_ltspice.asc",
                LtspiceAsc,
                crate::cad::ltspice::convert,
            ),
            ("sample.ipc2581", Ipc2581, crate::document::ipc2581::convert),
        ];
        assert_eq!(cases.len(), ELECTRONICS_DESIGN_FORMATS.len());
        for (fixture, format, direct) in cases {
            assert_dispatch_matches_converter(fixture, format, direct);
        }
    }

    #[test]
    fn gated_reader_descriptors_keep_their_names_order_and_file_names() {
        use SourceFormat::*;

        let table: Vec<(SourceFormat, &str, &[&str], &[&str])> = GATED_READER_FORMATS
            .iter()
            .map(|spec| (spec.format, spec.name, spec.suffixes, spec.file_names))
            .collect();
        let expected: [(SourceFormat, &str, &[&str], &[&str]); 13] = [
            (Eml, "EML", &[], &[]),
            (Emlx, "EMLX", &[], &[]),
            (Mbox, "MBOX", &[], &[]),
            (Mhtml, "MHTML", &[], &[]),
            (Sqlite, "SQLITE", &[], &[]),
            (Geopackage, "GEOPACKAGE", &[], &[]),
            (DicomDir, "DICOMDIR", &[".dicomdir"], &["dicomdir"]),
            (
                DicomSr,
                "DICOM SR",
                &[".dicom-sr", ".dicom-sr.dcm", ".sr.dcm"],
                &[],
            ),
            (Dicom, "DICOM", &[], &[]),
            (Vsd, "VSD", &[], &[]),
            (Hdf5, "HDF5", &[], &[]),
            (Cgns, "CGNS", &[], &[]),
            (Jpeg2000, "JPEG2000", &[], &[]),
        ];
        assert_eq!(table, expected);

        // The arms these formats had in the extension `match`. Plain DICOM
        // had none of its own: the content decides `.dcm` and `.dicom`.
        let arms: [(&[&str], SourceFormat); 11] = [
            (&["gpkg"], Geopackage),
            (&["vss", "vst", "vsw"], Vsd),
            (&["cgns"], Cgns),
            (&["h5", "hdf5", "hdf", "h5part"], Hdf5),
            (&["sqlite", "sqlite3", "db"], Sqlite),
            (&["eml"], Eml),
            (&["emlx"], Emlx),
            (&["mbox"], Mbox),
            (&["mht", "mhtml"], Mhtml),
            (&["jp2", "j2k", "j2c", "jpc", "jpx"], Jpeg2000),
            (&["dicom-sr", "sr"], DicomSr),
        ];
        assert_extensions_select_like_their_arms(&arms);
        let listed: usize = GATED_READER_FORMATS
            .iter()
            .map(|spec| spec.extensions.len())
            .sum();
        let pinned: usize = arms.iter().map(|(extensions, _)| extensions.len()).sum();
        assert_eq!(listed, pinned);
        for extension in ["vsd", "dcm", "dicom"] {
            assert_eq!(format_of_extension(extension), None, "{extension}");
        }

        // The file names that select a DICOMDIR and a structured report
        // still do, after the endings of the families tried before them; a
        // file-name ending still wins over the extensions; and the content
        // still decides `.dcm` and `.dicom`.
        let mut dicom = vec![0; 128];
        dicom.extend_from_slice(b"DICM");
        dicom.extend_from_slice(&[0; 64]);
        let directory = tempfile::tempdir().unwrap();
        let cases: [(&str, &[u8], SourceFormat); 14] = [
            ("dicomdir", b"", DicomDir),
            ("DICOMDIR", b"", DicomDir),
            ("study.dicomdir", b"", DicomDir),
            ("sales.chart.json.dicomdir", b"", DicomDir),
            ("report.dicom-sr", b"", DicomSr),
            ("report.dicom-sr.dcm", b"", DicomSr),
            ("REPORT.SR.DCM", b"", DicomSr),
            ("report.sr", b"", DicomSr),
            ("scan.dicomdir.proto", b"", Protobuf),
            ("mail.eml.sbml", b"", Sbml),
            ("table.db.xsd", b"", Xsd),
            ("test-scan.jp2.xml", b"", Junit),
            ("scan.dcm", &dicom, Dicom),
            ("scan.dicom", b"plain", Dicom),
        ];
        for (name, body, format) in cases {
            let path = directory.path().join(name);
            fs::write(&path, body).unwrap();
            assert_eq!(SourceFormat::detect(&path).unwrap(), format, "{name}");
        }
        let not_visio = directory.path().join("drawing.vsd");
        fs::write(&not_visio, b"plain").unwrap();
        assert!(matches!(
            SourceFormat::detect(&not_visio),
            Err(Error::InvalidInput(message))
                if message == "VSD input is not a legacy Visio Compound File Binary document"
        ));
    }

    #[test]
    fn gated_reader_descriptors_say_what_a_build_without_the_feature_leaves_out() {
        use SourceFormat::*;

        let features: [(SourceFormat, &str, bool); 9] = [
            (Eml, "mail", cfg!(feature = "mail")),
            (Emlx, "mail", cfg!(feature = "mail")),
            (Mbox, "mail", cfg!(feature = "mail")),
            (Mhtml, "mail", cfg!(feature = "mail")),
            (Sqlite, "sqlite", cfg!(feature = "sqlite")),
            (Geopackage, "sqlite", cfg!(feature = "sqlite")),
            (DicomDir, "dicom", cfg!(feature = "dicom")),
            (DicomSr, "dicom", cfg!(feature = "dicom")),
            (Dicom, "dicom", cfg!(feature = "dicom")),
        ];
        let directory = tempfile::tempdir().unwrap();
        let input = directory.path().join("input");
        fs::write(&input, b"").unwrap();
        for (format, feature, enabled) in features {
            let spec = GATED_READER_FORMATS
                .iter()
                .find(|spec| spec.format == format)
                .unwrap();
            let mut sink = FnPageConsumer(|_: Page| Ok(()));
            let result = (spec.convert)(&input, &ConvertOptions::default(), &mut sink);
            // The words the converter dispatch used for a format the build
            // leaves out.
            let left_out =
                format!("{format} input needs document-svg built with the `{feature}` feature");
            let says_left_out =
                matches!(&result, Err(Error::Unsupported(message)) if *message == left_out);
            assert_eq!(says_left_out, !enabled, "{format}: {result:?}");
        }
    }

    #[cfg(all(feature = "mail", feature = "sqlite", feature = "dicom"))]
    #[test]
    fn gated_reader_descriptors_convert_like_their_converters() {
        use SourceFormat::*;

        let fixtures: [(&str, SourceFormat, ConvertFn); 10] = [
            ("flowed_message.eml", Eml, crate::document::eml::convert),
            ("sample.emlx", Emlx, crate::document::emlx::convert),
            ("sample.sqlite", Sqlite, crate::document::sqlite::convert),
            (
                "sample_features.gpkg",
                Geopackage,
                crate::geospatial::geopackage::convert,
            ),
            (
                "dicom_set/DICOMDIR",
                DicomDir,
                crate::document::dicom::convert_directory,
            ),
            ("sample_sr.dcm", DicomSr, crate::document::dicom::convert),
            ("sample_rgb.dcm", Dicom, crate::document::dicom::convert),
            ("sample.vsd", Vsd, crate::document::legacy_visio::convert),
            ("sample.h5", Hdf5, crate::document::hdf5::convert_hdf5),
            ("sample.cgns", Cgns, crate::document::hdf5::convert_cgns),
        ];
        for (fixture, format, direct) in fixtures {
            assert_dispatch_matches_converter(fixture, format, direct);
        }
        let written: [(&str, &[u8], SourceFormat, ConvertFn); 2] = [
            (
                "inbox.mbox",
                b"From a@example.test Thu Jan  1 00:00:00 2026\nFrom: a@example.test\nSubject: Hi\n\nHello\n",
                Mbox,
                crate::document::mbox::convert,
            ),
            (
                "page.mht",
                b"MIME-Version: 1.0\r\nContent-Type: multipart/related; boundary=\"b\"; type=\"text/html\"\r\n\r\n--b\r\nContent-Type: text/html; charset=utf-8\r\nContent-Location: http://example.test/\r\n\r\n<html><body><p>Hello</p></body></html>\r\n--b--\r\n",
                Mhtml,
                crate::document::mhtml::convert,
            ),
        ];
        // JPEG 2000 is the one format left out here: its descriptor holds
        // `crate::document::jpeg2000::convert`, the converter its arm
        // called, and the JPEG 2000 tests convert through the dispatch.
        assert_eq!(
            fixtures.len() + written.len() + 1,
            GATED_READER_FORMATS.len()
        );
        for (name, body, format, direct) in written {
            assert_dispatch_matches_converter_for(name, body, format, direct);
        }
    }

    #[test]
    fn cad_and_model_descriptors_keep_their_names_order_and_extensions() {
        use SourceFormat::*;

        let table: Vec<(SourceFormat, &str, &[&str], &[&str])> = CAD_AND_MODEL_FORMATS
            .iter()
            .map(|spec| (spec.format, spec.name, spec.suffixes, spec.file_names))
            .collect();
        let expected: [(SourceFormat, &str, &[&str], &[&str]); 21] = [
            (Dxf, "DXF", &[], &[]),
            (Gerber, "GERBER", &[], &[]),
            (Hpgl, "HPGL", &[], &[]),
            (Gcode, "GCODE", &[], &[]),
            (Excellon, "EXCELLON", &[], &[]),
            (Stl, "STL", &[], &[]),
            (Step, "STEP", &[], &[]),
            (Sxf, "SXF", &[], &[]),
            (Sfc, "SXF (SFC)", &[], &[]),
            (Obj, "OBJ", &[], &[]),
            (Ply, "PLY", &[], &[]),
            (ThreeMf, "3MF", &[], &[]),
            (Gltf, "GLTF", &[], &[]),
            (Collada, "COLLADA", &[], &[]),
            (X3d, "X3D", &[], &[]),
            (Vrml, "VRML", &[], &[]),
            (Iges, "IGES", &[], &[]),
            (Simulation, "SIMULATION", &[], &[]),
            (OpenScad, "OPENSCAD", &[], &[]),
            (Amf, "AMF", &[], &[]),
            (Off, "OFF", &[], &[]),
        ];
        assert_eq!(table, expected);

        // The arms these formats had in the extension `match`, in the order
        // they stood there. STEP and SXF had none of their own: the content
        // decides the Part 21 extensions.
        let arms: [(&[&str], SourceFormat); 19] = [
            (&["dxf"], Dxf),
            (
                &[
                    "gbr", "gerber", "gtl", "gbl", "gts", "gbs", "gto", "gbo", "gko", "gm1", "gm2",
                    "art", "pho", "cmp", "sol", "sts",
                ],
                Gerber,
            ),
            (&["plt", "hpgl", "hpg", "gl2", "prn"], Hpgl),
            (&["gcode", "ngc", "tap", "gco", "cnc"], Gcode),
            (&["drl", "drd", "xln", "exc"], Excellon),
            (&["stl"], Stl),
            (&["gltf", "glb"], Gltf),
            (&["dae"], Collada),
            (&["x3d"], X3d),
            (&["wrl", "vrml"], Vrml),
            (&["ply"], Ply),
            (&["3mf"], ThreeMf),
            (&["sfc"], Sfc),
            (&["iges", "igs"], Iges),
            (&["obj"], Obj),
            (
                &["msh", "vtk", "vtu", "vtp", "vti", "vtr", "vts"],
                Simulation,
            ),
            (&["scad"], OpenScad),
            (&["amf"], Amf),
            (&["off"], Off),
        ];
        assert_extensions_select_like_their_arms(&arms);
        let listed: usize = CAD_AND_MODEL_FORMATS
            .iter()
            .map(|spec| spec.extensions.len())
            .sum();
        let pinned: usize = arms.iter().map(|(extensions, _)| extensions.len()).sum();
        assert_eq!(listed, pinned);
        for extension in ["stc", "step", "stp", "p21", "stpnc", "p2z", "sfz", "nc"] {
            assert_eq!(format_of_extension(extension), None, "{extension}");
        }

        // A file-name ending still wins over these extensions, and the
        // content still decides the extensions that stayed out of the
        // descriptors: a Part 21 file is an SFC drawing, an SXF drawing or a
        // STEP model by what it declares; `.stc` is a StarOffice Calc
        // template or a Gerber layer; `.nc` is NetCDF or G-code.
        let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
        let sxf = fs::read(fixtures.join("sxf/pair.p21")).unwrap();
        let sfc = fs::read(fixtures.join("sxf/pair.sfc")).unwrap();
        let calc = fs::read(fixtures.join("sample.sxc")).unwrap();
        let netcdf = fs::read(fixtures.join("sample_netcdf.nc")).unwrap();
        let model: &[u8] = b"ISO-10303-21;\nHEADER;\nFILE_SCHEMA(('CONFIG_CONTROL_DESIGN'));\nENDSEC;\nDATA;\nENDSEC;\nEND-ISO-10303-21;\n";
        let directory = tempfile::tempdir().unwrap();
        let mut cases: Vec<(String, &[u8], SourceFormat)> = vec![
            ("part.stl.sbml".into(), b"", Sbml),
            ("board.gbr.xsd".into(), b"", Xsd),
            ("test-part.step.xml".into(), b"", Junit),
            ("part.dxf.csl.json".into(), b"", CslJson),
            ("part.obj.txt".into(), b"", Text),
            ("layer.stc".into(), b"G04 layer*\n", Gerber),
            ("LAYER.STC".into(), b"", Gerber),
            ("sheet.stc".into(), &calc, Ods),
            ("grid.nc".into(), &netcdf, Netcdf),
            ("path.nc".into(), b"G1 X1 Y1\n", Gcode),
            ("PATH.NC".into(), b"", Gcode),
            ("drawing.sfc".into(), &sxf, Sfc),
            ("drawing.sfc".into(), model, Sfc),
        ];
        for extension in ["step", "stp", "p21", "stpnc", "STEP", "P21"] {
            cases.push((format!("sfc.{extension}"), &sfc, Sfc));
            cases.push((format!("sxf.{extension}"), &sxf, Sxf));
            cases.push((format!("model.{extension}"), model, Step));
            cases.push((format!("empty.{extension}"), b"", Step));
        }
        for (name, body, format) in cases {
            let path = directory.path().join(&name);
            fs::write(&path, body).unwrap();
            assert_eq!(SourceFormat::detect(&path).unwrap(), format, "{name}");
        }
        // A Part 21 file that cannot be read is still an error, not a STEP
        // model.
        assert!(SourceFormat::detect(Path::new("no-such-directory/model.step")).is_err());

        // A zipped SXF archive is still refused with the same words, and a
        // `.p2z` or `.sfz` file that is not a ZIP is still left to content
        // sniffing.
        for (name, package, drawing) in
            [("drawing.p2z", "P2Z", "p21"), ("DRAWING.SFZ", "SFZ", "sfc")]
        {
            let path = directory.path().join(name);
            fs::write(&path, b"PK\x03\x04ISO-10303-21;").unwrap();
            let expected = format!(
                "SXF {package} archives are not supported ({}); unzip a trusted copy locally, keep any SAF and raster files, and pass the .{drawing} drawing for a partial preview only",
                path.display()
            );
            assert!(
                matches!(
                    SourceFormat::detect(&path),
                    Err(Error::Unsupported(message)) if message == expected
                ),
                "{name}"
            );
            fs::write(&path, &sxf).unwrap();
            assert_eq!(
                SourceFormat::detect(&path).map_err(|error| error.to_string()),
                SourceFormat::detect_from_content(&path).map_err(|error| error.to_string()),
                "{name}"
            );
        }
    }

    #[test]
    fn cad_and_model_descriptors_convert_like_their_converters() {
        use SourceFormat::*;
        use std::io::Write;

        // The converters the arms of the dispatch called.
        let shared: ConvertFn = crate::cad::convert;
        let vrml: ConvertFn = |input, options, sink| {
            let file = std::fs::File::open(input)?;
            crate::cad::vrml::convert(file, options, sink)
        };
        let off: ConvertFn = |input, options, sink| {
            let file = std::fs::File::open(input)?;
            crate::cad::off::convert(file, options, sink)
        };

        let fixtures: [(&str, SourceFormat, ConvertFn); 9] = [
            ("binary_line.dxf", Dxf, shared),
            ("sxf/pair.p21", Sxf, crate::cad::sxf::convert),
            ("sxf/pair.sfc", Sfc, crate::cad::sxf::sfc::convert),
            ("triangle.gltf", Gltf, shared),
            ("triangle.glb", Gltf, shared),
            ("triangle.dae", Collada, shared),
            ("triangle.x3d", X3d, shared),
            ("sample.wrl", Vrml, vrml),
            ("sample.scad", OpenScad, crate::document::openscad::convert),
        ];
        for (fixture, format, direct) in fixtures {
            assert_dispatch_matches_converter(fixture, format, direct);
        }
        assert_dispatch_matches_converter("sample.amf", Amf, crate::cad::amf::convert);

        let iges = format!(
            "{:72}S{:07}\n{:72}G{:07}\n{:72}D{:07}\n{:72}D{:07}\n{:72}P{:07}\n{:72}T{:07}\n",
            "Synthetic IGES line",
            1,
            "1H,,1H;,4HSTEP,4HFILE,16,38,6,38,15,4HSTEP,1.,1,4HINCH,1,0.01;",
            1,
            "     110       1       0       0       0       0       0       000000000",
            1,
            "     110       0       0       1       0                               0",
            2,
            "110,0.,0.,0.,10.,20.,30.;",
            1,
            "S      1G      1D      2P      1",
            1
        );
        let mut package = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        package
            .start_file("3D/3dmodel.model", zip::write::SimpleFileOptions::default())
            .unwrap();
        package
            .write_all(
                br#"<?xml version="1.0" encoding="UTF-8"?>
<model unit="millimeter" xmlns="http://schemas.microsoft.com/3dmanufacturing/core/2015/02">
  <resources>
    <object id="1" type="model">
      <mesh>
        <vertices>
          <vertex x="0" y="0" z="0" />
          <vertex x="10" y="0" z="0" />
          <vertex x="0" y="10" z="0" />
        </vertices>
        <triangles>
          <triangle v1="0" v2="1" v3="2" />
        </triangles>
      </mesh>
    </object>
  </resources>
  <build>
    <item objectid="1" />
  </build>
</model>"#,
            )
            .unwrap();
        let threemf = package.finish().unwrap().into_inner();

        let written: [(&str, &[u8], SourceFormat, ConvertFn); 16] = [
            (
                "line.dxf",
                b"0\nSECTION\n2\nENTITIES\n0\nLINE\n8\n0\n10\n0.0\n20\n0.0\n11\n10.0\n21\n10.0\n0\nENDSEC\n0\nEOF\n",
                Dxf,
                shared,
            ),
            (
                "copper.gbr",
                b"%FSLAX25Y25*%\n%MOMM*%\n%ADD10C,0.3000*%\nD10*\nX0500000Y0500000D02*\nX4500000Y0500000D01*\nM02*\n",
                Gerber,
                shared,
            ),
            (
                "plot.plt",
                b"IN;SP1;PA100,100;PD900,100,900,650,100,650,100,100;PU;SP0;",
                Hpgl,
                shared,
            ),
            // `.prn` has no reader of its own in `crate::cad::convert`,
            // which sniffs the content as it did.
            (
                "plot.prn",
                b"IN;SP1;PA100,100;PD900,100,900,650,100,650,100,100;PU;SP0;",
                Hpgl,
                shared,
            ),
            (
                "path.gcode",
                b"G21\nG90\nG0 X0 Y0\nG1 X10 Y0 F300\nG1 X10 Y10\n",
                Gcode,
                shared,
            ),
            (
                "path.nc",
                b"G21\nG90\nG0 X0 Y0\nG1 X10 Y0 F300\nG1 X10 Y10\n",
                Gcode,
                shared,
            ),
            (
                "holes.drl",
                b"M48\nMETRIC,TZ\nT01C0.8\n%\nT01\nX10.000Y10.000\nX20.000Y10.000\nM30\n",
                Excellon,
                shared,
            ),
            (
                "part.stl",
                b"solid part\nfacet normal 0 0 1\nouter loop\nvertex 0 0 0\nvertex 10 0 0\nvertex 0 10 0\nendloop\nendfacet\nendsolid part\n",
                Stl,
                shared,
            ),
            (
                "part.step",
                b"ISO-10303-21;\nHEADER;\nFILE_DESCRIPTION((''),'2;1');\nFILE_NAME('part.step','2026-01-01',(''),(''),'','','');\nFILE_SCHEMA(('CONFIG_CONTROL_DESIGN'));\nENDSEC;\nDATA;\n#10 = CARTESIAN_POINT('', (0.0, 0.0, 0.0));\n#11 = CARTESIAN_POINT('', (60.0, 0.0, 0.0));\n#20 = VERTEX_POINT('', #10);\n#21 = VERTEX_POINT('', #11);\n#30 = EDGE_CURVE('', #20, #21, #0, .T.);\nENDSEC;\nEND-ISO-10303-21;\n",
                Step,
                shared,
            ),
            (
                "part.obj",
                b"v 0 0 0\nv 10 0 0\nv 0 10 0\nf 1 2 3\n",
                Obj,
                shared,
            ),
            (
                "part.ply",
                b"ply\nformat ascii 1.0\nelement vertex 3\nproperty float x\nproperty float y\nproperty float z\nelement face 1\nproperty list uchar int vertex_indices\nend_header\n0 0 0\n100 0 0\n50 80 0\n3 0 1 2\n",
                Ply,
                shared,
            ),
            ("part.3mf", &threemf, ThreeMf, shared),
            ("part.igs", iges.as_bytes(), Iges, shared),
            (
                "mesh.vtk",
                b"# vtk DataFile Version 3.0\nSynthetic quad\nASCII\nDATASET UNSTRUCTURED_GRID\nPOINTS 4 float\n0.0 0.0 0.0\n50.0 0.0 0.0\n50.0 50.0 0.0\n0.0 50.0 0.0\nCELLS 1 5\n4 0 1 2 3\nCELL_TYPES 1\n9\n",
                Simulation,
                shared,
            ),
            (
                "mesh.msh",
                b"$MeshFormat\n2.2 0 8\n$EndMeshFormat\n$Nodes\n3\n1 0 0 0\n2 10 0 0\n3 0 10 0\n$EndNodes\n$Elements\n1\n1 2 2 0 1 1 2 3\n$EndElements\n",
                Simulation,
                shared,
            ),
            (
                "surface.off",
                b"OFF 4 1 4\n0 0 0\n100 0 0\n100 100 0\n0 100 0\n4 0 1 2 3\n",
                Off,
                off,
            ),
        ];
        for (name, body, format, direct) in written {
            assert_dispatch_matches_converter_for(name, body, format, direct);
        }

        // Every format of the family is converted above.
        let converted: Vec<SourceFormat> = fixtures
            .iter()
            .map(|&(_, format, _)| format)
            .chain(written.iter().map(|&(_, _, format, _)| format))
            .chain([Amf])
            .collect();
        for spec in CAD_AND_MODEL_FORMATS {
            assert!(converted.contains(&spec.format), "{}", spec.format);
        }
    }

    #[test]
    fn solver_data_descriptors_keep_their_names_order_and_file_names() {
        use SourceFormat::*;

        let table: Vec<(SourceFormat, &str, &[&str], &[&str])> = SOLVER_DATA_FORMATS
            .iter()
            .map(|spec| (spec.format, spec.name, spec.suffixes, spec.file_names))
            .collect();
        let expected: [(SourceFormat, &str, &[&str], &[&str]); 15] = [
            (Unv, "UNV", &[], &[]),
            (Su2, "SU2", &[], &[]),
            (OpenFoam, "OPENFOAM", &[], &[]),
            (
                OpenFoamField,
                "OPENFOAM-FIELD",
                &[".foamfield", ".foam-field"],
                &[],
            ),
            (Tecplot, "TECPLOT", &[], &[]),
            (Ensight, "ENSIGHT", &[], &[]),
            (Plot3d, "PLOT3D", &[], &[]),
            (Cdb, "CDB", &[], &[]),
            (Abaqus, "ABAQUS", &[], &[]),
            (Nastran, "NASTRAN", &[], &[]),
            (Op2, "OP2", &[], &[]),
            (LsDyna, "LSDYNA", &[], &[]),
            (Medit, "MEDIT", &[], &[]),
            (Netcdf, "NETCDF", &[], &[]),
            (Exodus, "EXODUS", &[], &[]),
        ];
        assert_eq!(table, expected);

        // The arms these formats had in the extension `match`. The
        // OpenFOAM field had none: its file-name endings select it.
        let arms: [(&[&str], SourceFormat); 15] = [
            (&["unv"], Unv),
            (&["su2"], Su2),
            (&["foam"], OpenFoam),
            (&["case"], Ensight),
            (&["tec", "tecplot", "tp"], Tecplot),
            (&["p3d", "plot3d", "p3"], Plot3d),
            (&["exo", "ex2", "ex2m", "exii"], Exodus),
            (&["nc3", "cdf"], Netcdf),
            (&["cdb"], Cdb),
            (&["inp"], Abaqus),
            (&["op2"], Op2),
            (&["bdf", "nas", "nastran"], Nastran),
            (&["k"], LsDyna),
            (&["meshb"], Medit),
            (&["medit"], Medit),
        ];
        assert_extensions_select_like_their_arms(&arms);
        let listed: usize = SOLVER_DATA_FORMATS
            .iter()
            .map(|spec| spec.extensions.len())
            .sum();
        let pinned: usize = arms.iter().map(|(extensions, _)| extensions.len()).sum();
        assert_eq!(listed, pinned);
        for extension in ["foamfield", "foam-field", "geo", "dat", "e", "key", "nc"] {
            assert_eq!(format_of_extension(extension), None, "{extension}");
        }

        // The OpenFOAM field endings keep their place among the file-name
        // checks, any ending wins over the extensions of the other
        // formats, and `.nc` is still NetCDF or G-code by its content.
        let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
        let directory = tempfile::tempdir().unwrap();
        let cases: [(&str, Vec<u8>, SourceFormat); 10] = [
            ("p.foamfield", Vec::new(), OpenFoamField),
            ("U.FOAM-FIELD", b"{}".to_vec(), OpenFoamField),
            ("p.csl.json.foamfield", Vec::new(), OpenFoamField),
            ("p.foamfield.csl.json", Vec::new(), CslJson),
            ("p.foamfield.sbml", Vec::new(), Sbml),
            ("mesh.unv.xsd", Vec::new(), Xsd),
            ("test-mesh.inp.xml", Vec::new(), Junit),
            ("mesh.inp.foamfield", Vec::new(), OpenFoamField),
            (
                "grid.nc",
                fs::read(fixtures.join("sample_netcdf.nc")).unwrap(),
                Netcdf,
            ),
            ("path.nc", b"G1 X1 Y1\n".to_vec(), Gcode),
        ];
        for (name, body, format) in cases {
            let path = directory.path().join(name);
            fs::write(&path, body).unwrap();
            assert_eq!(SourceFormat::detect(&path).unwrap(), format, "{name}");
        }
    }

    #[test]
    fn solver_data_descriptors_convert_like_their_converters() {
        use SourceFormat::*;

        // The converter the dispatch chose for an EnSight file before the
        // format moved into a descriptor.
        fn ensight_before_the_registry(
            input: &Path,
            options: &ConvertOptions,
            sink: &mut dyn PageConsumer,
        ) -> Result<Vec<String>> {
            let extension = input
                .extension()
                .and_then(|value| value.to_str())
                .unwrap_or_default();
            if extension.eq_ignore_ascii_case("case") {
                crate::cad::simulation::convert_ensight_case(input, options, sink)
            } else {
                let file = std::fs::File::open(input)?;
                crate::cad::simulation::convert_ensight_geometry(file, options, sink)
            }
        }

        let cases: [(&str, SourceFormat, ConvertFn); 13] = [
            ("sample.unv", Unv, |input, options, sink| {
                let file = std::fs::File::open(input)?;
                crate::cad::simulation::convert_unv(file, options, sink)
            }),
            ("sample.su2", Su2, |input, options, sink| {
                let file = std::fs::File::open(input)?;
                crate::cad::simulation::convert_su2(file, options, sink)
            }),
            (
                "openfoam_case/sample.foam",
                OpenFoam,
                crate::cad::simulation::convert_openfoam,
            ),
            (
                "sample.foamfield",
                OpenFoamField,
                crate::cad::openfoam_field::convert,
            ),
            ("sample_tecplot.dat", Tecplot, |input, options, sink| {
                let file = std::fs::File::open(input)?;
                crate::cad::simulation::convert_tecplot(file, options, sink)
            }),
            ("sample_ensight.case", Ensight, ensight_before_the_registry),
            ("sample_ensight.geo", Ensight, ensight_before_the_registry),
            ("sample_plot3d.p3d", Plot3d, |input, options, sink| {
                let file = std::fs::File::open(input)?;
                crate::cad::simulation::convert_plot3d(file, options, sink)
            }),
            ("sample.cdb", Cdb, |input, options, sink| {
                let file = std::fs::File::open(input)?;
                crate::cad::simulation::convert_cdb(file, options, sink)
            }),
            ("sample.op2", Op2, crate::document::op2::convert),
            ("medit_binary_v2.meshb", Medit, |input, options, sink| {
                let file = std::fs::File::open(input)?;
                crate::cad::simulation::convert_medit(file, options, sink)
            }),
            ("sample_netcdf.nc", Netcdf, crate::document::netcdf::convert),
            (
                "sample.exo",
                Exodus,
                crate::document::netcdf::convert_exodus,
            ),
        ];
        for (fixture, format, direct) in cases {
            assert_dispatch_matches_converter(fixture, format, direct);
        }

        // No fixture is an Abaqus, Nastran or LS-DYNA deck, so small ones
        // are written here.
        let decks: [(&str, &[u8], SourceFormat, ConvertFn); 3] = [
            (
                "part.inp",
                b"*Heading\nOne triangle\n*Node\n1, 0, 0, 0\n2, 1, 0, 0\n3, 0, 1, 0\n*Element, type=CPS3\n1, 1, 2, 3\n",
                Abaqus,
                |input, options, sink| {
                    let file = std::fs::File::open(input)?;
                    crate::cad::simulation::convert_abaqus(file, options, sink)
                },
            ),
            (
                "plate.bdf",
                b"$ Nastran free-field mesh\nGRID,1,,0.,0.,0.\nGRID,2,,1.,0.,0.\nGRID,3,,0.,1.,2.\nCTRIA3,10,1,1,2,3\nENDDATA\n",
                Nastran,
                |input, options, sink| {
                    let file = std::fs::File::open(input)?;
                    crate::cad::simulation::convert_nastran(file, options, sink)
                },
            ),
            (
                "panel.k",
                b"*KEYWORD\n*ELEMENT_SHELL\n1,1,1,2,3,4\n*NODE\n1,0,0,0\n2,100,0,0\n3,100,50,2\n4,0,50,2\n*END\n",
                LsDyna,
                |input, options, sink| {
                    let file = std::fs::File::open(input)?;
                    crate::cad::simulation::convert_lsdyna(file, options, sink)
                },
            ),
        ];
        for (name, body, format, direct) in decks {
            assert_dispatch_matches_converter_for(name, body, format, direct);
        }
    }

    #[test]
    fn building_and_point_cloud_descriptors_keep_their_names_order_and_extensions() {
        use SourceFormat::*;

        let table: Vec<(SourceFormat, &str, &[&str], &[&str])> = BUILDING_AND_POINT_CLOUD_FORMATS
            .iter()
            .map(|spec| (spec.format, spec.name, spec.suffixes, spec.file_names))
            .collect();
        let expected: [(SourceFormat, &str, &[&str], &[&str]); 9] = [
            (Ifc, "IFC", &[], &[]),
            (IfcXml, "IFCXML", &[], &[]),
            (IfcZip, "IFCZIP", &[], &[]),
            (E57, "E57", &[], &[]),
            (Las, "LAS", &[], &[]),
            (Pcd, "PCD", &[], &[]),
            (Pts, "PTS", &[], &[]),
            (Ptx, "PTX", &[], &[]),
            (Xyz, "XYZ", &[], &[]),
        ];
        assert_eq!(table, expected);

        // The arms these formats had in the extension `match`. `.ifc` is
        // decided by content, so no descriptor lists it.
        let arms: [(&[&str], SourceFormat); 8] = [
            (&["pcd"], Pcd),
            (&["pts"], Pts),
            (&["ptx"], Ptx),
            (&["xyz"], Xyz),
            (&["e57"], E57),
            (&["las", "laz"], Las),
            (&["ifcxml"], IfcXml),
            (&["ifczip"], IfcZip),
        ];
        assert_extensions_select_like_their_arms(&arms);
        let listed: usize = BUILDING_AND_POINT_CLOUD_FORMATS
            .iter()
            .map(|spec| spec.extensions.len())
            .sum();
        let pinned: usize = arms.iter().map(|(extensions, _)| extensions.len()).sum();
        assert_eq!(listed, pinned);
        assert_eq!(format_of_extension("ifc"), None);

        // A file-name ending still wins over these extensions, and the
        // content still decides `.ifc`.
        let directory = tempfile::tempdir().unwrap();
        let cases: [(&str, &[u8], SourceFormat); 6] = [
            ("scan.xyz.sbml", b"", Sbml),
            ("scan.las.xsd", b"", Xsd),
            ("test-model.ifcxml.xml", b"", Junit),
            ("model.ifc", b"ISO-10303-21;\n", Ifc),
            ("MODEL.IFC", b"", Ifc),
            (
                "model2.ifc",
                b"<?xml version=\"1.0\"?><ifcXML xmlns=\"http://www.buildingsmart-tech.org/ifcXML/IFC4/Add2\"/>",
                IfcXml,
            ),
        ];
        for (name, body, format) in cases {
            let path = directory.path().join(name);
            fs::write(&path, body).unwrap();
            assert_eq!(SourceFormat::detect(&path).unwrap(), format, "{name}");
        }
    }

    // Reads E57 and LAS fixtures, which only a build with the `pointcloud`
    // feature can.
    #[cfg(feature = "pointcloud")]
    #[test]
    fn building_and_point_cloud_descriptors_convert_like_their_converters() {
        use SourceFormat::*;

        let ifc_text: ConvertFn = |input, options, sink| {
            let file = std::fs::File::open(input)?;
            crate::cad::ifc::convert(file, options, sink)
        };
        let ifc_xml: ConvertFn = |input, options, sink| {
            let file = std::fs::File::open(input)?;
            crate::cad::ifc::convert_ifcxml(file, options, sink)
        };
        let cases: [(&str, SourceFormat, ConvertFn); 8] = [
            ("sample.ifc", Ifc, ifc_text),
            ("sample_ifcxml.ifcxml", IfcXml, ifc_xml),
            ("sample_e57_bunny.e57", E57, crate::cad::e57::convert),
            ("sample_rgb.las", Las, crate::cad::convert),
            ("point_cloud_ascii.pcd", Pcd, crate::cad::convert),
            ("sample.pts", Pts, |input, options, sink| {
                let file = std::fs::File::open(input)?;
                crate::cad::pts::convert(file, options, sink)
            }),
            ("sample.ptx", Ptx, |input, options, sink| {
                let file = std::fs::File::open(input)?;
                crate::cad::ptx::convert(file, options, sink)
            }),
            ("sample.xyz", Xyz, |input, options, sink| {
                let file = std::fs::File::open(input)?;
                crate::cad::xyz::convert(file, options, sink)
            }),
        ];
        for (fixture, format, direct) in cases {
            assert_dispatch_matches_converter(fixture, format, direct);
        }

        // An ifcXML document named `.ifc` is still read as ifcXML, and an
        // archive of the IFC fixture stands in for an ifcZIP fixture.
        let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
        let ifcxml = fs::read(fixtures.join("sample_ifcxml.ifcxml")).unwrap();
        assert_dispatch_matches_converter_for("renamed.ifc", &ifcxml, IfcXml, ifc_xml);
        let ifc = fs::read(fixtures.join("sample.ifc")).unwrap();
        let archive = zip_archive_of(&[("model.ifc", &ifc)]);
        assert_dispatch_matches_converter_for(
            "model.ifczip",
            &archive,
            IfcZip,
            crate::cad::ifc::convert_ifczip,
        );
    }
}
