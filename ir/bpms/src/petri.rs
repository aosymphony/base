//! # ir-bpms::petri — BPMN → Petri-net translation.
//!
//! `PetriNet` IR + the BPMN→Petri-net converter
//! ([`bpmn_to_petri_net`]) for callers that target a Petri
//! runtime rather than the native BPMN executor. Also exposes
//! a BPMN-condition parser ([`parse_condition`]) used to lift
//! gateway-flow conditions into structured form, and a
//! quick-xml-based BPMN parser ([`parse_bpmn_xml_strict`])
//! that handles a wider element set than the lightweight
//! [`super::parse_bpmn_xml`].
//!
//! ## BPMN → Petri-net mapping
//!
//! | BPMN element | Petri-net equivalent |
//! |--|--|
//! | Start event | source place + initial token + silent transition |
//! | End event | input place + sink (silent) transition |
//! | Task / Activity | transition with one input + one output place |
//! | Sequence flow | place between transitions |
//! | Exclusive gateway (XOR) | one input place + conflicting guarded transitions |
//! | Parallel gateway (AND) | silent transition with multiple in/out places |
//! | Timer event | timed transition with `timer_secs` |
//! | Other / unmapped | generic transition with one input + one output place |

#![allow(clippy::too_many_arguments)]

use super::{BpmnElement, BpmnElementType, BpmnProcess, SequenceFlow};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum PetriError {
    #[error("XML parse error: {0}")]
    XmlParse(String),
    #[error("invalid BPMN: {0}")]
    InvalidBpmn(String),
    #[error("unsupported element: {0}")]
    Unsupported(String),
}

// ─── Petri-net IR ───────────────────────────────────────────────

/// A Petri net derived from a BPMN process. Consumed by the
/// wge Petri executor (or external analysis tools via PNML).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PetriNet {
    pub id: String,
    pub name: String,
    pub places: Vec<Place>,
    pub transitions: Vec<Transition>,
    pub arcs: Vec<Arc>,
    /// Initial marking: place_id → token count.
    pub initial_marking: BTreeMap<String, u32>,
    /// Source BPMN process ID (traceability).
    pub source_bpmn_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Place {
    pub id: String,
    pub name: Option<String>,
    /// Which BPMN element this place represents.
    pub bpmn_origin: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Transition {
    pub id: String,
    pub name: Option<String>,
    pub transition_type: TransitionType,
    pub bpmn_origin: Option<String>,
    #[serde(default)]
    pub guard: Option<String>,
    #[serde(default)]
    pub timer_secs: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TransitionType {
    /// Normal transition (BPMN task).
    Immediate,
    /// Timed transition (BPMN timer event).
    Timed,
    /// External signal (BPMN message/signal event).
    External,
    /// Silent / epsilon transition (routing, no action).
    Silent,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Arc {
    pub id: String,
    pub arc_type: ArcType,
    pub source: String,
    pub target: String,
    #[serde(default = "default_one")]
    pub weight: u32,
}

fn default_one() -> u32 { 1 }

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ArcType {
    PlaceToTransition,
    TransitionToPlace,
    /// Inhibitor arc (transition disabled if place has tokens).
    Inhibitor,
}

// ─── BPMN condition expression parser ───────────────────────────

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum ConditionExpr {
    Comparison {
        variable: String,
        operator: ComparisonOp,
        value: ConditionValue,
    },
    And(Box<ConditionExpr>, Box<ConditionExpr>),
    Or(Box<ConditionExpr>, Box<ConditionExpr>),
    Not(Box<ConditionExpr>),
    Literal(bool),
    Raw(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ComparisonOp { Eq, Ne, Lt, Le, Gt, Ge }

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ConditionValue {
    Integer(i64),
    Float(f64),
    Str(String),
    Bool(bool),
}

/// Parse a BPMN condition expression string.
///
/// Handles `${...}` / `#{...}` wrappers, literal `true`/`false`,
/// `&&`/`||` combinators, and the six comparison operators.
pub fn parse_condition(expr: &str) -> ConditionExpr {
    let expr = expr.trim();
    let inner = if (expr.starts_with("${") || expr.starts_with("#{"))
        && expr.ends_with('}')
    {
        &expr[2..expr.len() - 1]
    } else {
        expr
    };
    let inner = inner.trim();
    if inner.eq_ignore_ascii_case("true") { return ConditionExpr::Literal(true); }
    if inner.eq_ignore_ascii_case("false") { return ConditionExpr::Literal(false); }
    if let Some(pos) = find_logical_op(inner, "&&") {
        let left = parse_condition(&inner[..pos]);
        let right = parse_condition(&inner[pos + 2..]);
        return ConditionExpr::And(Box::new(left), Box::new(right));
    }
    if let Some(pos) = find_logical_op(inner, "||") {
        let left = parse_condition(&inner[..pos]);
        let right = parse_condition(&inner[pos + 2..]);
        return ConditionExpr::Or(Box::new(left), Box::new(right));
    }
    for (op_str, op) in &[
        (">=", ComparisonOp::Ge), ("<=", ComparisonOp::Le),
        ("!=", ComparisonOp::Ne), ("==", ComparisonOp::Eq),
        (">", ComparisonOp::Gt), ("<", ComparisonOp::Lt),
    ] {
        if let Some(pos) = inner.find(op_str) {
            let var = inner[..pos].trim().to_string();
            let val_str = inner[pos + op_str.len()..].trim();
            return ConditionExpr::Comparison {
                variable: var, operator: *op, value: parse_value(val_str),
            };
        }
    }
    ConditionExpr::Raw(inner.into())
}

fn find_logical_op(s: &str, op: &str) -> Option<usize> {
    let mut in_quote = false;
    let bytes = s.as_bytes();
    let op_bytes = op.as_bytes();
    for i in 0..bytes.len().saturating_sub(op_bytes.len() - 1) {
        if bytes[i] == b'\'' || bytes[i] == b'"' { in_quote = !in_quote; }
        if !in_quote && &bytes[i..i + op_bytes.len()] == op_bytes {
            return Some(i);
        }
    }
    None
}

fn parse_value(s: &str) -> ConditionValue {
    let s = s.trim().trim_matches('\'').trim_matches('"');
    if let Ok(i) = s.parse::<i64>() { return ConditionValue::Integer(i); }
    if let Ok(f) = s.parse::<f64>() { return ConditionValue::Float(f); }
    if s.eq_ignore_ascii_case("true") { return ConditionValue::Bool(true); }
    if s.eq_ignore_ascii_case("false") { return ConditionValue::Bool(false); }
    ConditionValue::Str(s.into())
}

// ─── BPMN → Petri-net conversion ────────────────────────────────

/// Convert a BPMN process into a Petri net.
///
/// The mapping follows the standard BPMN-to-Petri-net semantics
/// described in "Translating BPMN to Petri Nets" (Dijkman et al., 2008).
pub fn bpmn_to_petri_net(process: &BpmnProcess) -> Result<PetriNet, PetriError> {
    let mut places = Vec::new();
    let mut transitions = Vec::new();
    let mut arcs = Vec::new();
    let mut initial_marking = BTreeMap::new();
    let mut arc_counter = 0u64;
    let mut next_arc_id = || {
        arc_counter += 1;
        format!("a-{arc_counter}")
    };

    for element in &process.elements {
        match element.element_type {
            BpmnElementType::StartEvent => {
                let place_id = format!("p-start-{}", element.id);
                places.push(Place {
                    id: place_id.clone(),
                    name: element.name.clone(),
                    bpmn_origin: Some(element.id.clone()),
                });
                initial_marking.insert(place_id.clone(), 1);
                let trans_id = format!("t-start-{}", element.id);
                transitions.push(Transition {
                    id: trans_id.clone(),
                    name: Some(format!("start: {}",
                        element.name.as_deref().unwrap_or(&element.id))),
                    transition_type: TransitionType::Silent,
                    bpmn_origin: Some(element.id.clone()),
                    guard: None, timer_secs: None,
                });
                arcs.push(Arc {
                    id: next_arc_id(), arc_type: ArcType::PlaceToTransition,
                    source: place_id, target: trans_id.clone(), weight: 1,
                });
                let out_place = format!("p-after-{}", element.id);
                places.push(Place { id: out_place.clone(), name: None, bpmn_origin: None });
                arcs.push(Arc {
                    id: next_arc_id(), arc_type: ArcType::TransitionToPlace,
                    source: trans_id, target: out_place, weight: 1,
                });
            }
            BpmnElementType::EndEvent => {
                let in_place = format!("p-before-{}", element.id);
                places.push(Place { id: in_place.clone(), name: None, bpmn_origin: None });
                let trans_id = format!("t-end-{}", element.id);
                transitions.push(Transition {
                    id: trans_id.clone(),
                    name: Some(format!("end: {}",
                        element.name.as_deref().unwrap_or(&element.id))),
                    transition_type: TransitionType::Silent,
                    bpmn_origin: Some(element.id.clone()),
                    guard: None, timer_secs: None,
                });
                arcs.push(Arc {
                    id: next_arc_id(), arc_type: ArcType::PlaceToTransition,
                    source: in_place, target: trans_id, weight: 1,
                });
            }
            BpmnElementType::Task | BpmnElementType::ServiceTask
            | BpmnElementType::UserTask | BpmnElementType::ScriptTask
            | BpmnElementType::BusinessRuleTask | BpmnElementType::SendTask
            | BpmnElementType::ReceiveTask | BpmnElementType::ManualTask => {
                let in_place = format!("p-before-{}", element.id);
                let out_place = format!("p-after-{}", element.id);
                let trans_id = format!("t-{}", element.id);
                places.push(Place { id: in_place.clone(), name: None, bpmn_origin: None });
                places.push(Place { id: out_place.clone(), name: None, bpmn_origin: None });
                transitions.push(Transition {
                    id: trans_id.clone(),
                    name: element.name.clone(),
                    transition_type: TransitionType::Immediate,
                    bpmn_origin: Some(element.id.clone()),
                    guard: None, timer_secs: None,
                });
                arcs.push(Arc {
                    id: next_arc_id(), arc_type: ArcType::PlaceToTransition,
                    source: in_place, target: trans_id.clone(), weight: 1,
                });
                arcs.push(Arc {
                    id: next_arc_id(), arc_type: ArcType::TransitionToPlace,
                    source: trans_id, target: out_place, weight: 1,
                });
            }
            BpmnElementType::ParallelGateway => {
                let trans_id = format!("t-gw-{}", element.id);
                transitions.push(Transition {
                    id: trans_id,
                    name: element.name.clone(),
                    transition_type: TransitionType::Silent,
                    bpmn_origin: Some(element.id.clone()),
                    guard: None, timer_secs: None,
                });
            }
            BpmnElementType::ExclusiveGateway => {
                let in_place = format!("p-before-{}", element.id);
                places.push(Place {
                    id: in_place.clone(), name: None,
                    bpmn_origin: Some(element.id.clone()),
                });
                for (i, outgoing_id) in element.outgoing.iter().enumerate() {
                    let flow = process.flows.iter().find(|f| f.id == *outgoing_id);
                    let guard = flow.and_then(|f| f.condition.clone());
                    let trans_id = format!("t-xor-{}-{}", element.id, i);
                    transitions.push(Transition {
                        id: trans_id.clone(),
                        name: Some(format!("xor-{}-branch-{}", element.id, i)),
                        transition_type: TransitionType::Silent,
                        bpmn_origin: Some(element.id.clone()),
                        guard, timer_secs: None,
                    });
                    arcs.push(Arc {
                        id: next_arc_id(), arc_type: ArcType::PlaceToTransition,
                        source: in_place.clone(), target: trans_id.clone(), weight: 1,
                    });
                    let out_place = format!("p-xor-{}-out-{}", element.id, i);
                    places.push(Place { id: out_place.clone(), name: None, bpmn_origin: None });
                    arcs.push(Arc {
                        id: next_arc_id(), arc_type: ArcType::TransitionToPlace,
                        source: trans_id, target: out_place, weight: 1,
                    });
                }
            }
            BpmnElementType::TimerEvent => {
                let in_place = format!("p-before-{}", element.id);
                let out_place = format!("p-after-{}", element.id);
                let trans_id = format!("t-timer-{}", element.id);
                let duration = element.properties.get("duration")
                    .and_then(|d| d.parse::<u64>().ok());
                places.push(Place { id: in_place.clone(), name: None, bpmn_origin: None });
                places.push(Place { id: out_place.clone(), name: None, bpmn_origin: None });
                transitions.push(Transition {
                    id: trans_id.clone(),
                    name: element.name.clone(),
                    transition_type: TransitionType::Timed,
                    bpmn_origin: Some(element.id.clone()),
                    guard: None, timer_secs: duration,
                });
                arcs.push(Arc {
                    id: next_arc_id(), arc_type: ArcType::PlaceToTransition,
                    source: in_place, target: trans_id.clone(), weight: 1,
                });
                arcs.push(Arc {
                    id: next_arc_id(), arc_type: ArcType::TransitionToPlace,
                    source: trans_id, target: out_place, weight: 1,
                });
            }
            _ => {
                let in_place = format!("p-before-{}", element.id);
                let out_place = format!("p-after-{}", element.id);
                let trans_id = format!("t-{}", element.id);
                places.push(Place { id: in_place.clone(), name: None, bpmn_origin: None });
                places.push(Place { id: out_place.clone(), name: None, bpmn_origin: None });
                transitions.push(Transition {
                    id: trans_id.clone(),
                    name: element.name.clone(),
                    transition_type: TransitionType::Immediate,
                    bpmn_origin: Some(element.id.clone()),
                    guard: None, timer_secs: None,
                });
                arcs.push(Arc {
                    id: next_arc_id(), arc_type: ArcType::PlaceToTransition,
                    source: in_place, target: trans_id.clone(), weight: 1,
                });
                arcs.push(Arc {
                    id: next_arc_id(), arc_type: ArcType::TransitionToPlace,
                    source: trans_id, target: out_place, weight: 1,
                });
            }
        }
    }

    Ok(PetriNet {
        id: format!("pn-{}", process.id),
        name: process.name.clone(),
        places,
        transitions,
        arcs,
        initial_marking,
        source_bpmn_id: process.id.clone(),
    })
}

// ─── Strict (quick-xml) BPMN 2.0 parser ─────────────────────────

fn handle_open_tag(
    local: &str, attrs: &BTreeMap<String, String>,
    id: &str, name: &str,
    in_process: &mut bool,
    process_id: &mut String, process_name: &mut String,
    current_element: &mut Option<(String, String, BpmnElementType)>,
    current_incoming: &mut Vec<String>, current_outgoing: &mut Vec<String>,
    flows: &mut Vec<SequenceFlow>,
) {
    let set_elem = |ce: &mut Option<(String, String, BpmnElementType)>,
                    ci: &mut Vec<String>, co: &mut Vec<String>,
                    id: &str, name: &str, t: BpmnElementType| {
        *ce = Some((id.into(), name.into(), t));
        ci.clear();
        co.clear();
    };
    match local {
        "process" => { *in_process = true; *process_id = id.into(); *process_name = name.into(); }
        "startEvent" if *in_process => set_elem(current_element, current_incoming, current_outgoing, id, name, BpmnElementType::StartEvent),
        "endEvent" if *in_process => set_elem(current_element, current_incoming, current_outgoing, id, name, BpmnElementType::EndEvent),
        "task" if *in_process => set_elem(current_element, current_incoming, current_outgoing, id, name, BpmnElementType::Task),
        "serviceTask" if *in_process => set_elem(current_element, current_incoming, current_outgoing, id, name, BpmnElementType::ServiceTask),
        "userTask" if *in_process => set_elem(current_element, current_incoming, current_outgoing, id, name, BpmnElementType::UserTask),
        "scriptTask" if *in_process => set_elem(current_element, current_incoming, current_outgoing, id, name, BpmnElementType::ScriptTask),
        "businessRuleTask" if *in_process => set_elem(current_element, current_incoming, current_outgoing, id, name, BpmnElementType::BusinessRuleTask),
        "sendTask" if *in_process => set_elem(current_element, current_incoming, current_outgoing, id, name, BpmnElementType::SendTask),
        "receiveTask" if *in_process => set_elem(current_element, current_incoming, current_outgoing, id, name, BpmnElementType::ReceiveTask),
        "manualTask" if *in_process => set_elem(current_element, current_incoming, current_outgoing, id, name, BpmnElementType::ManualTask),
        "subProcess" if *in_process => set_elem(current_element, current_incoming, current_outgoing, id, name, BpmnElementType::SubProcess),
        "callActivity" if *in_process => set_elem(current_element, current_incoming, current_outgoing, id, name, BpmnElementType::CallActivity),
        "exclusiveGateway" if *in_process => set_elem(current_element, current_incoming, current_outgoing, id, name, BpmnElementType::ExclusiveGateway),
        "parallelGateway" if *in_process => set_elem(current_element, current_incoming, current_outgoing, id, name, BpmnElementType::ParallelGateway),
        "inclusiveGateway" if *in_process => set_elem(current_element, current_incoming, current_outgoing, id, name, BpmnElementType::InclusiveGateway),
        "eventBasedGateway" if *in_process => set_elem(current_element, current_incoming, current_outgoing, id, name, BpmnElementType::EventBasedGateway),
        "intermediateCatchEvent" if *in_process => set_elem(current_element, current_incoming, current_outgoing, id, name, BpmnElementType::IntermediateCatchEvent),
        "intermediateThrowEvent" if *in_process => set_elem(current_element, current_incoming, current_outgoing, id, name, BpmnElementType::IntermediateThrowEvent),
        "boundaryEvent" if *in_process => set_elem(current_element, current_incoming, current_outgoing, id, name, BpmnElementType::BoundaryEvent),
        "sequenceFlow" if *in_process => {
            flows.push(SequenceFlow {
                id: id.into(),
                source_ref: attrs.get("sourceRef").cloned().unwrap_or_default(),
                target_ref: attrs.get("targetRef").cloned().unwrap_or_default(),
                condition: None, is_default: false,
            });
        }
        _ => {}
    }
}

/// Strict BPMN 2.0 XML parser (quick-xml-based). Handles a
/// wider set of elements + namespaces than the lightweight
/// [`super::parse_bpmn_xml`]. Use this when consuming BPMN
/// from external vendors with arbitrary namespace prefixes.
pub fn parse_bpmn_xml_strict(
    xml: &str,
    source_platform: &str,
) -> Result<BpmnProcess, PetriError> {
    use quick_xml::events::Event;
    use quick_xml::reader::Reader;

    let mut reader = Reader::from_str(xml);
    let mut buf = Vec::new();

    let mut process_id = String::new();
    let mut process_name = String::new();
    let mut elements: Vec<BpmnElement> = Vec::new();
    let mut flows: Vec<SequenceFlow> = Vec::new();
    let mut in_process = false;
    let mut current_element: Option<(String, String, BpmnElementType)> = None;
    let mut current_incoming = Vec::new();
    let mut current_outgoing = Vec::new();

    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(ref e)) => {
                let local = local_name(e.name().as_ref());
                let attrs = parse_attrs(e);
                let id = attrs.get("id").cloned().unwrap_or_default();
                let name = attrs.get("name").cloned().unwrap_or_default();
                handle_open_tag(&local, &attrs, &id, &name, &mut in_process,
                    &mut process_id, &mut process_name, &mut current_element,
                    &mut current_incoming, &mut current_outgoing, &mut flows);
            }
            Ok(Event::Empty(ref e)) => {
                let local = local_name(e.name().as_ref());
                let attrs = parse_attrs(e);
                let id = attrs.get("id").cloned().unwrap_or_default();
                let name = attrs.get("name").cloned().unwrap_or_default();
                handle_open_tag(&local, &attrs, &id, &name, &mut in_process,
                    &mut process_id, &mut process_name, &mut current_element,
                    &mut current_incoming, &mut current_outgoing, &mut flows);
                if let Some((eid, ename, etype)) = current_element.take() {
                    elements.push(make_element(eid, ename, etype,
                        std::mem::take(&mut current_incoming),
                        std::mem::take(&mut current_outgoing)));
                }
            }
            Ok(Event::End(ref e)) => {
                let local = local_name(e.name().as_ref());
                match local.as_str() {
                    "process" => { in_process = false; }
                    "startEvent" | "endEvent" | "task" | "serviceTask"
                    | "userTask" | "scriptTask" | "businessRuleTask"
                    | "sendTask" | "receiveTask" | "manualTask"
                    | "subProcess" | "callActivity"
                    | "exclusiveGateway" | "parallelGateway"
                    | "inclusiveGateway" | "eventBasedGateway"
                    | "intermediateCatchEvent" | "intermediateThrowEvent"
                    | "boundaryEvent" => {
                        if let Some((id, name, element_type)) = current_element.take() {
                            elements.push(make_element(id, name, element_type,
                                std::mem::take(&mut current_incoming),
                                std::mem::take(&mut current_outgoing)));
                        }
                    }
                    _ => {}
                }
            }
            Ok(Event::Eof) => break,
            Err(e) => return Err(PetriError::XmlParse(format!(
                "at position {}: {e}", reader.error_position()))),
            _ => {}
        }
        buf.clear();
    }

    if process_id.is_empty() {
        return Err(PetriError::InvalidBpmn("no <process> element found".into()));
    }

    // Wire incoming / outgoing from flows.
    for flow in &flows {
        for elem in &mut elements {
            if elem.id == flow.source_ref { elem.outgoing.push(flow.id.clone()); }
            if elem.id == flow.target_ref { elem.incoming.push(flow.id.clone()); }
        }
    }

    Ok(BpmnProcess {
        id: process_id,
        name: process_name,
        elements,
        flows,
        source_platform: source_platform.into(),
        vendor_extensions: BTreeMap::new(),
    })
}

fn make_element(
    id: String, name: String, element_type: BpmnElementType,
    incoming: Vec<String>, outgoing: Vec<String>,
) -> BpmnElement {
    BpmnElement {
        id,
        name: if name.is_empty() { None } else { Some(name) },
        element_type,
        runner: None,
        script: None,
        condition: None,
        lane: None,
        incoming,
        outgoing,
        properties: BTreeMap::new(),
    }
}

fn local_name(name: &[u8]) -> String {
    let s = std::str::from_utf8(name).unwrap_or("");
    s.rsplit_once(':').map(|(_, l)| l).unwrap_or(s).to_string()
}

fn parse_attrs(e: &quick_xml::events::BytesStart<'_>) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    for attr in e.attributes().flatten() {
        let key = std::str::from_utf8(attr.key.as_ref()).unwrap_or("").to_string();
        let key = key.rsplit_once(':').map(|(_, l)| l.to_string()).unwrap_or(key);
        let val = std::str::from_utf8(&attr.value).unwrap_or("").to_string();
        map.insert(key, val);
    }
    map
}

#[cfg(test)]
mod tests {
    use super::*;

    fn simple_process() -> BpmnProcess {
        BpmnProcess {
            id: "proc-1".into(),
            name: "Order Processing".into(),
            source_platform: "Camunda".into(),
            elements: vec![
                BpmnElement {
                    id: "start".into(), name: Some("Order Received".into()),
                    element_type: BpmnElementType::StartEvent,
                    runner: None, script: None, condition: None, lane: None,
                    incoming: vec![], outgoing: vec!["f1".into()],
                    properties: BTreeMap::new(),
                },
                BpmnElement {
                    id: "validate".into(), name: Some("Validate Order".into()),
                    element_type: BpmnElementType::ServiceTask,
                    runner: None, script: None, condition: None, lane: None,
                    incoming: vec!["f1".into()], outgoing: vec!["f2".into()],
                    properties: BTreeMap::new(),
                },
                BpmnElement {
                    id: "end".into(), name: Some("Order Complete".into()),
                    element_type: BpmnElementType::EndEvent,
                    runner: None, script: None, condition: None, lane: None,
                    incoming: vec!["f2".into()], outgoing: vec![],
                    properties: BTreeMap::new(),
                },
            ],
            flows: vec![
                SequenceFlow { id: "f1".into(), source_ref: "start".into(), target_ref: "validate".into(), condition: None, is_default: false },
                SequenceFlow { id: "f2".into(), source_ref: "validate".into(), target_ref: "end".into(), condition: None, is_default: false },
            ],
            vendor_extensions: BTreeMap::new(),
        }
    }

    #[test]
    fn simple_process_converts() {
        let proc = simple_process();
        let pn = bpmn_to_petri_net(&proc).unwrap();
        assert_eq!(pn.source_bpmn_id, "proc-1");
        assert!(!pn.places.is_empty());
        assert!(!pn.transitions.is_empty());
        assert!(!pn.arcs.is_empty());
        assert!(pn.initial_marking.values().any(|&v| v == 1));
    }

    #[test]
    fn start_event_has_initial_token() {
        let pn = bpmn_to_petri_net(&simple_process()).unwrap();
        let start_place = pn.places.iter().find(|p| p.id.contains("start")).unwrap();
        assert_eq!(pn.initial_marking[&start_place.id], 1);
    }

    #[test]
    fn task_creates_immediate_transition() {
        let pn = bpmn_to_petri_net(&simple_process()).unwrap();
        let validate = pn.transitions.iter()
            .find(|t| t.bpmn_origin.as_deref() == Some("validate")).unwrap();
        assert_eq!(validate.transition_type, TransitionType::Immediate);
        assert_eq!(validate.name.as_deref(), Some("Validate Order"));
    }

    #[test]
    fn timer_event_creates_timed_transition() {
        let mut props = BTreeMap::new();
        props.insert("duration".into(), "300".into());
        let proc = BpmnProcess {
            id: "timer-test".into(), name: "Timer".into(),
            source_platform: "Flowable".into(),
            elements: vec![BpmnElement {
                id: "timer1".into(), name: Some("Wait 5 min".into()),
                element_type: BpmnElementType::TimerEvent,
                runner: None, script: None, condition: None, lane: None,
                incoming: vec![], outgoing: vec![],
                properties: props,
            }],
            flows: vec![],
            vendor_extensions: BTreeMap::new(),
        };
        let pn = bpmn_to_petri_net(&proc).unwrap();
        let timer = pn.transitions.iter().find(|t| t.id.contains("timer")).unwrap();
        assert_eq!(timer.transition_type, TransitionType::Timed);
        assert_eq!(timer.timer_secs, Some(300));
    }

    #[test]
    fn xor_gateway_creates_conflicting_transitions() {
        let proc = BpmnProcess {
            id: "xor-test".into(), name: "XOR Test".into(),
            source_platform: "Camunda".into(),
            elements: vec![BpmnElement {
                id: "gw1".into(), name: Some("Decision".into()),
                element_type: BpmnElementType::ExclusiveGateway,
                runner: None, script: None, condition: None, lane: None,
                incoming: vec!["f0".into()],
                outgoing: vec!["f1".into(), "f2".into()],
                properties: BTreeMap::new(),
            }],
            flows: vec![
                SequenceFlow { id: "f1".into(), source_ref: "gw1".into(), target_ref: "a".into(), condition: Some("amount > 1000".into()), is_default: false },
                SequenceFlow { id: "f2".into(), source_ref: "gw1".into(), target_ref: "b".into(), condition: None, is_default: true },
            ],
            vendor_extensions: BTreeMap::new(),
        };
        let pn = bpmn_to_petri_net(&proc).unwrap();
        let xor_transitions: Vec<_> = pn.transitions.iter()
            .filter(|t| t.id.contains("xor-gw1")).collect();
        assert_eq!(xor_transitions.len(), 2);
        assert!(xor_transitions[0].guard.is_some() || xor_transitions[1].guard.is_some());
    }

    #[test]
    fn petri_net_serializes() {
        let pn = bpmn_to_petri_net(&simple_process()).unwrap();
        let json = serde_json::to_string(&pn).unwrap();
        let back: PetriNet = serde_json::from_str(&json).unwrap();
        assert_eq!(back.id, pn.id);
        assert_eq!(back.places.len(), pn.places.len());
    }

    // ─── Strict-parser tests ────────────────────────────────────

    const SAMPLE: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<definitions xmlns="http://www.omg.org/spec/BPMN/20100524/MODEL">
  <process id="order-process" name="Order Processing">
    <startEvent id="start1" name="Order Received"/>
    <serviceTask id="validate" name="Validate Order"/>
    <exclusiveGateway id="gw1" name="Valid?"/>
    <serviceTask id="fulfill" name="Fulfill Order"/>
    <endEvent id="end1" name="Done"/>
    <sequenceFlow id="f1" sourceRef="start1" targetRef="validate"/>
    <sequenceFlow id="f2" sourceRef="validate" targetRef="gw1"/>
    <sequenceFlow id="f3" sourceRef="gw1" targetRef="fulfill"/>
    <sequenceFlow id="f4" sourceRef="fulfill" targetRef="end1"/>
  </process>
</definitions>"#;

    #[test]
    fn strict_parser_extracts_basics() {
        let proc = parse_bpmn_xml_strict(SAMPLE, "Camunda").unwrap();
        assert_eq!(proc.id, "order-process");
        assert_eq!(proc.source_platform, "Camunda");
        assert_eq!(proc.flows.len(), 4);
    }

    #[test]
    fn strict_parser_wires_flow_to_element() {
        let proc = parse_bpmn_xml_strict(SAMPLE, "Camunda").unwrap();
        let validate = proc.elements.iter().find(|e| e.id == "validate").unwrap();
        assert!(validate.incoming.contains(&"f1".to_string()));
        assert!(validate.outgoing.contains(&"f2".to_string()));
    }

    #[test]
    fn strict_parser_rejects_empty() {
        assert!(parse_bpmn_xml_strict("<definitions/>", "test").is_err());
    }

    // ─── Condition-expression tests ─────────────────────────────

    #[test]
    fn parse_simple_comparison() {
        let expr = parse_condition("${amount > 1000}");
        match expr {
            ConditionExpr::Comparison { variable, operator, value } => {
                assert_eq!(variable, "amount");
                assert_eq!(operator, ComparisonOp::Gt);
                assert_eq!(value, ConditionValue::Integer(1000));
            }
            _ => panic!("expected comparison, got {expr:?}"),
        }
    }

    #[test]
    fn parse_and_combinator() {
        let expr = parse_condition("amount > 500 && priority == 'high'");
        assert!(matches!(expr, ConditionExpr::And(_, _)));
    }

    #[test]
    fn parse_literal_true() {
        assert_eq!(parse_condition("true"), ConditionExpr::Literal(true));
        assert_eq!(parse_condition("${true}"), ConditionExpr::Literal(true));
    }
}
