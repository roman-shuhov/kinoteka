//! The UPnP side of the media server: the device description a television
//! reads first, the description of each service, and SOAP, the way its
//! actions are called and answered.

use super::ssdp::{CONNECTION_MANAGER, CONTENT_DIRECTORY, DEVICE, REGISTRAR};
use quick_xml::events::Event;
use quick_xml::Reader;
use std::collections::HashMap;

/// Text made safe to stand between XML tags or in an attribute.
pub fn esc(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 8);
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            // XML 1.0 has no place for most control characters: a stray one in a title would break the answer.
            c if (c as u32) < 0x20 && !matches!(c, '\t' | '\n' | '\r') => {}
            c => out.push(c),
        }
    }
    out
}

/// What the device description says about the server.
pub struct About<'a> {
    pub name: &'a str,
    pub udn: &'a str,
    pub version: &'a str,
    pub serial: &'a str,
    /// The web client, where the owner manages the library: `http://192.168.2.10:8321/`.
    pub web: &'a str,
}

/// The device description: what the server is and where its services are. Addresses are paths, read against
/// the description's own address.
pub fn description(a: &About) -> String {
    let service = |kind: &str, id: &str, name: &str| {
        format!(
            "<service><serviceType>{kind}</serviceType><serviceId>{id}</serviceId><SCPDURL>/dlna/{name}.xml</SCPDURL>\
             <controlURL>/dlna/control/{name}</controlURL><eventSubURL>/dlna/event/{name}</eventSubURL></service>"
        )
    };
    let icon = |mime: &str, size: u32, url: &str| {
        format!("<icon><mimetype>{mime}</mimetype><width>{size}</width><height>{size}</height><depth>24</depth><url>{url}</url></icon>")
    };
    format!(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n\
         <root xmlns=\"urn:schemas-upnp-org:device-1-0\" xmlns:dlna=\"urn:schemas-dlna-org:device-1-0\" xmlns:sec=\"http://www.sec.co.kr/dlna\">\
         <specVersion><major>1</major><minor>0</minor></specVersion><device><deviceType>{DEVICE}</deviceType>\
         <friendlyName>{name}</friendlyName><manufacturer>Kinoteka</manufacturer><manufacturerURL>https://kinotk.com</manufacturerURL>\
         <modelDescription>Kinoteka home media server</modelDescription><modelName>Kinoteka</modelName><modelNumber>{version}</modelNumber>\
         <modelURL>https://github.com/roman-shuhov/kinoteka</modelURL><serialNumber>{serial}</serialNumber><UDN>{udn}</UDN>\
         <dlna:X_DLNADOC>DMS-1.50</dlna:X_DLNADOC><sec:ProductCap>smi,DCM10,getMediaInfo.sec,getCaptionInfo.sec</sec:ProductCap>\
         <presentationURL>{web}</presentationURL><iconList>{}{}</iconList><serviceList>{}{}{}</serviceList></device></root>",
        icon("image/png", 180, "/dlna/icon/180.png"),
        icon("image/png", 512, "/dlna/icon/512.png"),
        service(CONTENT_DIRECTORY, "urn:upnp-org:serviceId:ContentDirectory", "ContentDirectory"),
        service(CONNECTION_MANAGER, "urn:upnp-org:serviceId:ConnectionManager", "ConnectionManager"),
        service(REGISTRAR, "urn:microsoft.com:serviceId:X_MS_MediaReceiverRegistrar", "MediaReceiverRegistrar"),
        name = esc(a.name),
        version = esc(a.version),
        serial = esc(a.serial),
        udn = esc(a.udn),
        web = esc(a.web),
    )
}

/// An argument of an action: its name, whether it is an answer, and the state variable it is of.
type Arg = (&'static str, bool, &'static str);
/// A state variable: its name, its type, whether it is evented, and the values it may take (none: any).
type Var = (&'static str, &'static str, bool, &'static [&'static str]);

fn scpd(actions: &[(&str, &[Arg])], vars: &[Var]) -> String {
    let mut out = String::from(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<scpd xmlns=\"urn:schemas-upnp-org:service-1-0\">\
         <specVersion><major>1</major><minor>0</minor></specVersion><actionList>",
    );
    for (name, args) in actions {
        out.push_str(&format!("<action><name>{name}</name><argumentList>"));
        for (arg, answer, var) in *args {
            let direction = if *answer { "out" } else { "in" };
            out.push_str(&format!(
                "<argument><name>{arg}</name><direction>{direction}</direction><relatedStateVariable>{var}</relatedStateVariable></argument>"
            ));
        }
        out.push_str("</argumentList></action>");
    }
    out.push_str("</actionList><serviceStateTable>");
    for (name, kind, events, allowed) in vars {
        let events = if *events { "yes" } else { "no" };
        out.push_str(&format!("<stateVariable sendEvents=\"{events}\"><name>{name}</name><dataType>{kind}</dataType>"));
        if !allowed.is_empty() {
            out.push_str("<allowedValueList>");
            for v in *allowed {
                out.push_str(&format!("<allowedValue>{v}</allowedValue>"));
            }
            out.push_str("</allowedValueList>");
        }
        out.push_str("</stateVariable>");
    }
    out.push_str("</serviceStateTable></scpd>");
    out
}

/// The description of a service, by the name its addresses use; `None` for one the server does not have.
pub fn service_description(name: &str) -> Option<String> {
    Some(match name {
        "ContentDirectory" => scpd(
            &[
                (
                    "Browse",
                    &[
                        ("ObjectID", false, "A_ARG_TYPE_ObjectID"),
                        ("BrowseFlag", false, "A_ARG_TYPE_BrowseFlag"),
                        ("Filter", false, "A_ARG_TYPE_Filter"),
                        ("StartingIndex", false, "A_ARG_TYPE_Index"),
                        ("RequestedCount", false, "A_ARG_TYPE_Count"),
                        ("SortCriteria", false, "A_ARG_TYPE_SortCriteria"),
                        ("Result", true, "A_ARG_TYPE_Result"),
                        ("NumberReturned", true, "A_ARG_TYPE_Count"),
                        ("TotalMatches", true, "A_ARG_TYPE_Count"),
                        ("UpdateID", true, "A_ARG_TYPE_UpdateID"),
                    ],
                ),
                ("GetSearchCapabilities", &[("SearchCaps", true, "SearchCapabilities")]),
                ("GetSortCapabilities", &[("SortCaps", true, "SortCapabilities")]),
                ("GetSystemUpdateID", &[("Id", true, "SystemUpdateID")]),
            ],
            &[
                ("A_ARG_TYPE_ObjectID", "string", false, &[]),
                ("A_ARG_TYPE_Result", "string", false, &[]),
                ("A_ARG_TYPE_BrowseFlag", "string", false, &["BrowseMetadata", "BrowseDirectChildren"]),
                ("A_ARG_TYPE_Filter", "string", false, &[]),
                ("A_ARG_TYPE_SortCriteria", "string", false, &[]),
                ("A_ARG_TYPE_Index", "ui4", false, &[]),
                ("A_ARG_TYPE_Count", "ui4", false, &[]),
                ("A_ARG_TYPE_UpdateID", "ui4", false, &[]),
                ("SearchCapabilities", "string", false, &[]),
                ("SortCapabilities", "string", false, &[]),
                ("SystemUpdateID", "ui4", true, &[]),
            ],
        ),
        "ConnectionManager" => scpd(
            &[
                ("GetProtocolInfo", &[("Source", true, "SourceProtocolInfo"), ("Sink", true, "SinkProtocolInfo")]),
                ("GetCurrentConnectionIDs", &[("ConnectionIDs", true, "CurrentConnectionIDs")]),
                (
                    "GetCurrentConnectionInfo",
                    &[
                        ("ConnectionID", false, "A_ARG_TYPE_ConnectionID"),
                        ("RcsID", true, "A_ARG_TYPE_RcsID"),
                        ("AVTransportID", true, "A_ARG_TYPE_AVTransportID"),
                        ("ProtocolInfo", true, "A_ARG_TYPE_ProtocolInfo"),
                        ("PeerConnectionManager", true, "A_ARG_TYPE_ConnectionManager"),
                        ("PeerConnectionID", true, "A_ARG_TYPE_ConnectionID"),
                        ("Direction", true, "A_ARG_TYPE_Direction"),
                        ("Status", true, "A_ARG_TYPE_ConnectionStatus"),
                    ],
                ),
            ],
            &[
                ("SourceProtocolInfo", "string", true, &[]),
                ("SinkProtocolInfo", "string", true, &[]),
                ("CurrentConnectionIDs", "string", true, &[]),
                (
                    "A_ARG_TYPE_ConnectionStatus",
                    "string",
                    false,
                    &["OK", "ContentFormatMismatch", "InsufficientBandwidth", "UnreliableChannel", "Unknown"],
                ),
                ("A_ARG_TYPE_ConnectionManager", "string", false, &[]),
                ("A_ARG_TYPE_Direction", "string", false, &["Input", "Output"]),
                ("A_ARG_TYPE_ProtocolInfo", "string", false, &[]),
                ("A_ARG_TYPE_ConnectionID", "i4", false, &[]),
                ("A_ARG_TYPE_AVTransportID", "i4", false, &[]),
                ("A_ARG_TYPE_RcsID", "i4", false, &[]),
            ],
        ),
        "MediaReceiverRegistrar" => scpd(
            &[
                ("IsAuthorized", &[("DeviceID", false, "A_ARG_TYPE_DeviceID"), ("Result", true, "A_ARG_TYPE_Result")]),
                (
                    "RegisterDevice",
                    &[
                        ("RegistrationReqMsg", false, "A_ARG_TYPE_RegistrationReqMsg"),
                        ("RegistrationRespMsg", true, "A_ARG_TYPE_RegistrationRespMsg"),
                    ],
                ),
                ("IsValidated", &[("DeviceID", false, "A_ARG_TYPE_DeviceID"), ("Result", true, "A_ARG_TYPE_Result")]),
            ],
            &[
                ("A_ARG_TYPE_DeviceID", "string", false, &[]),
                ("A_ARG_TYPE_Result", "int", false, &[]),
                ("A_ARG_TYPE_RegistrationReqMsg", "bin.base64", false, &[]),
                ("A_ARG_TYPE_RegistrationRespMsg", "bin.base64", false, &[]),
                ("AuthorizationGrantedUpdateID", "ui4", true, &[]),
                ("AuthorizationDeniedUpdateID", "ui4", true, &[]),
                ("ValidationSucceededUpdateID", "ui4", true, &[]),
                ("ValidationRevokedUpdateID", "ui4", true, &[]),
            ],
        ),
        _ => return None,
    })
}

/// The service type a control address belongs to.
pub fn service_type(name: &str) -> Option<&'static str> {
    match name {
        "ContentDirectory" => Some(CONTENT_DIRECTORY),
        "ConnectionManager" => Some(CONNECTION_MANAGER),
        "MediaReceiverRegistrar" => Some(REGISTRAR),
        _ => None,
    }
}

/// A call of an action: its name and its arguments by name.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Call {
    pub action: String,
    pub args: HashMap<String, String>,
}

impl Call {
    pub fn arg(&self, name: &str) -> &str {
        self.args.get(name).map(|v| v.trim()).unwrap_or("")
    }
}

/// Reads a SOAP request. The action is named by the SOAPACTION header (`"urn:…:ContentDirectory:1#Browse"`)
/// and by the element in the body; the arguments are that element's children, whatever prefixes they carry.
pub fn parse_call(header: Option<&str>, body: &str) -> Option<Call> {
    let mut reader = Reader::from_str(body.trim_start_matches('\u{feff}'));
    let mut depth = 0usize;
    let mut body_at: Option<usize> = None;
    let mut action: Option<String> = None;
    let mut current: Option<String> = None;
    let mut args = HashMap::new();
    loop {
        match reader.read_event() {
            Ok(Event::Start(e)) => {
                depth += 1;
                let name = String::from_utf8_lossy(e.local_name().as_ref()).to_string();
                match body_at {
                    None if name == "Body" => body_at = Some(depth),
                    Some(b) if depth == b + 1 && action.is_none() => action = Some(name),
                    Some(b) if depth == b + 2 && action.is_some() => {
                        args.insert(name.clone(), String::new());
                        current = Some(name);
                    }
                    _ => {}
                }
            }
            Ok(Event::Empty(e)) => {
                let name = String::from_utf8_lossy(e.local_name().as_ref()).to_string();
                match body_at {
                    Some(b) if depth == b && action.is_none() => action = Some(name),
                    Some(b) if depth == b + 1 && action.is_some() => {
                        args.insert(name, String::new());
                    }
                    _ => {}
                }
            }
            Ok(Event::Text(t)) => {
                if let Some(arg) = current.as_ref().and_then(|c| args.get_mut(c)) {
                    match t.unescape() {
                        Ok(s) => arg.push_str(&s),
                        Err(_) => arg.push_str(&String::from_utf8_lossy(&t)),
                    }
                }
            }
            Ok(Event::CData(t)) => {
                if let Some(arg) = current.as_ref().and_then(|c| args.get_mut(c)) {
                    arg.push_str(&String::from_utf8_lossy(&t));
                }
            }
            Ok(Event::End(_)) => {
                if body_at.is_some_and(|b| depth == b + 2) {
                    current = None;
                }
                if body_at == Some(depth) {
                    break;
                }
                depth = depth.saturating_sub(1);
            }
            Ok(Event::Eof) => break,
            Ok(_) => {}
            Err(_) => return None,
        }
    }
    let from_header = header.and_then(|h| h.trim().trim_matches('"').rsplit_once('#')).map(|(_, a)| a.trim().to_string());
    let action = from_header.filter(|a| !a.is_empty()).or(action)?;
    Some(Call { action, args })
}

/// The answer to an action of `service`, with its results in order.
pub fn response(service: &str, action: &str, results: &[(&str, String)]) -> String {
    let mut out = format!(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<s:Envelope xmlns:s=\"http://schemas.xmlsoap.org/soap/envelope/\" \
         s:encodingStyle=\"http://schemas.xmlsoap.org/soap/encoding/\"><s:Body><u:{action}Response xmlns:u=\"{service}\">"
    );
    for (name, value) in results {
        out.push_str(&format!("<{name}>{}</{name}>", esc(value)));
    }
    out.push_str(&format!("</u:{action}Response></s:Body></s:Envelope>"));
    out
}

/// The answer to an action that failed, with UPnP's code for why: 401 no such action, 402 bad arguments,
/// 701 no such object, 709 a sort it cannot do, 720 cannot process the request.
pub fn fault(code: u32, description: &str) -> String {
    format!(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<s:Envelope xmlns:s=\"http://schemas.xmlsoap.org/soap/envelope/\" \
         s:encodingStyle=\"http://schemas.xmlsoap.org/soap/encoding/\"><s:Body><s:Fault><faultcode>s:Client</faultcode>\
         <faultstring>UPnPError</faultstring><detail><UPnPError xmlns=\"urn:schemas-upnp-org:control-1-0\"><errorCode>{code}</errorCode>\
         <errorDescription>{}</errorDescription></UPnPError></detail></s:Fault></s:Body></s:Envelope>",
        esc(description)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_is_made_safe_for_xml() {
        assert_eq!(esc("Tom & Jerry <\"1\"> 'x'"), "Tom &amp; Jerry &lt;&quot;1&quot;&gt; &apos;x&apos;");
        assert_eq!(esc("a\u{1}b\tc"), "ab\tc");
        assert_eq!(esc("Ёжик в тумане"), "Ёжик в тумане");
    }

    #[test]
    fn a_browse_is_read_with_its_arguments() {
        let body = r#"<?xml version="1.0" encoding="utf-8"?>
<s:Envelope s:encodingStyle="http://schemas.xmlsoap.org/soap/encoding/" xmlns:s="http://schemas.xmlsoap.org/soap/envelope/">
<s:Body><u:Browse xmlns:u="urn:schemas-upnp-org:service:ContentDirectory:1">
<ObjectID>L1</ObjectID><BrowseFlag>BrowseDirectChildren</BrowseFlag><Filter>dc:title,res</Filter>
<StartingIndex>20</StartingIndex><RequestedCount>10</RequestedCount><SortCriteria/></u:Browse></s:Body></s:Envelope>"#;
        let call = parse_call(Some("\"urn:schemas-upnp-org:service:ContentDirectory:1#Browse\""), body).unwrap();
        assert_eq!(call.action, "Browse");
        assert_eq!(call.arg("ObjectID"), "L1");
        assert_eq!(call.arg("BrowseFlag"), "BrowseDirectChildren");
        assert_eq!(call.arg("StartingIndex"), "20");
        assert_eq!(call.arg("RequestedCount"), "10");
        assert_eq!(call.arg("SortCriteria"), "");
        assert_eq!(call.arg("Missing"), "");
    }

    #[test]
    fn the_action_comes_from_the_body_when_the_header_says_nothing() {
        let body = "<s:Envelope xmlns:s=\"http://schemas.xmlsoap.org/soap/envelope/\"><s:Body>\
                    <m:GetSystemUpdateID xmlns:m=\"urn:schemas-upnp-org:service:ContentDirectory:1\"/></s:Body></s:Envelope>";
        assert_eq!(parse_call(None, body).unwrap().action, "GetSystemUpdateID");
        // Arguments with a prefix and escaped text.
        let body =
            "<s:Envelope xmlns:s=\"x\"><s:Body><u:Browse xmlns:u=\"y\"><u:ObjectID>a&amp;b</u:ObjectID></u:Browse></s:Body></s:Envelope>";
        assert_eq!(parse_call(None, body).unwrap().arg("ObjectID"), "a&b");
        assert_eq!(parse_call(None, "not xml at all <"), None);
    }

    #[test]
    fn answers_and_faults_are_soap() {
        let r = response(CONTENT_DIRECTORY, "GetSystemUpdateID", &[("Id", "7".into())]);
        assert!(r.contains("<u:GetSystemUpdateIDResponse xmlns:u=\"urn:schemas-upnp-org:service:ContentDirectory:1\"><Id>7</Id>"));
        let r = response(CONTENT_DIRECTORY, "Browse", &[("Result", "<DIDL-Lite/>".into())]);
        assert!(r.contains("<Result>&lt;DIDL-Lite/&gt;</Result>"), "the result goes as text, escaped");
        let f = fault(701, "No such object");
        assert!(f.contains("<errorCode>701</errorCode>") && f.contains("<faultcode>s:Client</faultcode>"));
    }

    #[test]
    fn the_descriptions_are_well_formed() {
        let about = About { name: "Kinoteka & co", udn: "uuid:1", version: "0.3.0", serial: "ab", web: "http://192.168.2.10:8321/" };
        let d = description(&about);
        assert!(d.contains("<friendlyName>Kinoteka &amp; co</friendlyName>"));
        assert!(d.contains("<controlURL>/dlna/control/ContentDirectory</controlURL>"));
        for doc in [
            d,
            service_description("ContentDirectory").unwrap(),
            service_description("ConnectionManager").unwrap(),
            service_description("MediaReceiverRegistrar").unwrap(),
        ] {
            let mut reader = Reader::from_str(&doc);
            let mut depth = 0i32;
            loop {
                match reader.read_event().expect("well-formed") {
                    Event::Start(_) => depth += 1,
                    Event::End(_) => depth -= 1,
                    Event::Eof => break,
                    _ => {}
                }
            }
            assert_eq!(depth, 0);
        }
        assert!(service_description("AVTransport").is_none());
    }
}
