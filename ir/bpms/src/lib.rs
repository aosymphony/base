//! # ir-bpms — BPMN 2.0 executor (BPMS = business-process management suite)
//!
//! Directly executes BPMN 2.0 process definitions without requiring
//! migration to Petri nets, DAGs, or ao-wge YAML. Business users can
//! export BPMN from any compliant modeler and run it as-is.
//!
//! ## Two surfaces
//!
//! 1. **Native BPMN executor** — this module: `BpmnProcess` /
//!    `BpmnElement` / `SequenceFlow` + the lightweight
//!    [`parse_bpmn_xml`] + [`bpmn_to_wge_yaml`]. Used by all
//!    `tfm-{from,to}-bpms-<vendor>` adapters as the canonical
//!    BPMN IR.
//! 2. **BPMN → Petri-net** — the [`petri`] submodule:
//!    `PetriNet` / `Transition` / `Arc` types +
//!    `bpmn_to_petri_net` + a strict quick-xml parser +
//!    BPMN-condition expression parser. Used by `emt-lib-bpms-petri`
//!    to render BPMN as ao-wge Petri-net YAML for callers that
//!    prefer Petri semantics (formal soundness analysis,
//!    true concurrency).
//!
//! ## Supported BPMN elements
//!
//! | BPMN element | ao-wge mapping |
//! |---|---|
//! | `<startEvent>` | Entry point (implicit) |
//! | `<endEvent>` | Terminal node |
//! | `<task>` / `<serviceTask>` / `<scriptTask>` | Runner dispatch |
//! | `<userTask>` | HITL approval gate |
//! | `<exclusiveGateway>` | Conditional branch (XOR) |
//! | `<parallelGateway>` | Fork/join (AND) |
//! | `<inclusiveGateway>` | Conditional fork/join (OR) |
//! | `<sequenceFlow>` | Edge with optional condition |
//! | `<subProcess>` | Nested execution scope |
//! | `<timerEvent>` | Calendar trigger |
//! | `<messageEvent>` | Webhook/event trigger |
//! | `<lane>` / `<laneSet>` | Runner/role assignment |
//!
//! ## How it works
//!
//! 1. Parse BPMN 2.0 XML into a `BpmnProcess` (in-memory graph)
//! 2. Walk the graph from start events
//! 3. At each task: look up the runner from lane assignment or
//!    `implementation` attribute, dispatch via the runner registry
//! 4. At gateways: evaluate conditions, fork/join tokens
//! 5. At user tasks: pause for HITL approval
//! 6. At end events: mark process complete
//!
//! ## Example
//!
//! ```xml
//! <definitions xmlns="http://www.omg.org/spec/BPMN/20100524/MODEL">
//!   <process id="order-fulfillment" name="Order Fulfillment">
//!     <startEvent id="start"/>
//!     <task id="validate" name="Validate Order"/>
//!     <parallelGateway id="fork"/>
//!     <task id="pick" name="Pick Items"/>
//!     <task id="invoice" name="Generate Invoice"/>
//!     <parallelGateway id="join"/>
//!     <task id="ship" name="Ship Order"/>
//!     <endEvent id="end"/>
//!     <sequenceFlow sourceRef="start" targetRef="validate"/>
//!     <sequenceFlow sourceRef="validate" targetRef="fork"/>
//!     <sequenceFlow sourceRef="fork" targetRef="pick"/>
//!     <sequenceFlow sourceRef="fork" targetRef="invoice"/>
//!     <sequenceFlow sourceRef="pick" targetRef="join"/>
//!     <sequenceFlow sourceRef="invoice" targetRef="join"/>
//!     <sequenceFlow sourceRef="join" targetRef="ship"/>
//!     <sequenceFlow sourceRef="ship" targetRef="end"/>
//!   </process>
//! </definitions>
//! ```

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};

pub mod petri;

// ════════════════════════════════════════════════════════════════════
// BPMN data model
// ════════════════════════════════════════════════════════════════════

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BpmnProcess {
    pub id: String,
    pub name: String,
    pub elements: Vec<BpmnElement>,
    pub flows: Vec<SequenceFlow>,
    /// Source vendor identifier (e.g. `"camunda"`, `"activiti"`,
    /// `"flowable"`). Empty when the producer doesn't tag it.
    /// Filled by lift adapters; preserved through round-trip.
    #[serde(default)]
    pub source_platform: String,
    /// Process-level vendor-extension attributes that don't fit
    /// into per-element `properties`. Lift adapters use this to
    /// preserve information like `isExecutable` or secondary-
    /// process ids so that lower can reproduce the original
    /// document faithfully.
    #[serde(default)]
    pub vendor_extensions: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BpmnElement {
    pub id: String,
    pub name: Option<String>,
    pub element_type: BpmnElementType,
    /// Runner to use (from lane assignment or `implementation` attr).
    /// Filled by the native bpmn executor's parser; lift adapters
    /// generally leave this empty since the runner is resolved at
    /// execute-time, not lift-time.
    #[serde(default)]
    pub runner: Option<String>,
    /// Script content (for scriptTask).
    #[serde(default)]
    pub script: Option<String>,
    /// Condition expression (for gateway outgoing evaluation).
    #[serde(default)]
    pub condition: Option<String>,
    /// Lane / role assignment.
    #[serde(default)]
    pub lane: Option<String>,
    /// Incoming flow IDs (from `<incoming>` child elements). Filled
    /// by lift adapters that preserve flow-id metadata; empty when
    /// the parser only tracks edges via SequenceFlow.
    #[serde(default)]
    pub incoming: Vec<String>,
    /// Outgoing flow IDs (from `<outgoing>` child elements). Symmetric
    /// to `incoming`.
    #[serde(default)]
    pub outgoing: Vec<String>,
    /// Vendor-extension properties keyed by `<vendor>.<attr>` (e.g.
    /// `"camunda.formKey"`, `"camunda.assignee"`). Lift adapters
    /// populate these; lower writes them back as `<vendor>:<attr>`
    /// XML attributes. Special key `__bpmn_local_name` round-trips
    /// the source XML tag name when it doesn't fully determine
    /// `element_type` (e.g. timer events vs message events both
    /// using `intermediateCatchEvent`).
    #[serde(default)]
    pub properties: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum BpmnElementType {
    // Events
    StartEvent,
    EndEvent,
    IntermediateCatchEvent,
    IntermediateThrowEvent,
    BoundaryEvent,
    TimerEvent,
    SignalEvent,
    MessageEvent,
    ErrorEvent,

    // Activities
    Task,
    ServiceTask,
    UserTask,
    ScriptTask,
    BusinessRuleTask,
    SendTask,
    ReceiveTask,
    ManualTask,
    SubProcess,
    CallActivity,

    // Gateways
    ExclusiveGateway,
    ParallelGateway,
    InclusiveGateway,
    EventBasedGateway,
    ComplexGateway,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SequenceFlow {
    pub id: String,
    pub source_ref: String,
    pub target_ref: String,
    #[serde(default)]
    pub condition: Option<String>,
    /// Is this the default flow from a gateway?
    #[serde(default)]
    pub is_default: bool,
}

// ════════════════════════════════════════════════════════════════════
// BPMN XML parser (minimal, no external XML dep)
// ════════════════════════════════════════════════════════════════════

/// Parse a BPMN 2.0 XML string into a `BpmnProcess`.
/// This is a lightweight parser that handles the core BPMN elements.
/// For production use with complex BPMN files, consider using a
/// full XML parser (quick-xml, roxmltree).
pub fn parse_bpmn_xml(xml: &str) -> Result<BpmnProcess, String> {
    let process_id = extract_attr(xml, "process", "id")
        .unwrap_or_else(|| "unnamed".into());
    let process_name = extract_attr(xml, "process", "name")
        .unwrap_or_else(|| process_id.clone());

    let mut elements = Vec::new();
    let mut flows = Vec::new();

    // Parse elements.
    let element_types = [
        ("startEvent", BpmnElementType::StartEvent),
        ("endEvent", BpmnElementType::EndEvent),
        ("task", BpmnElementType::Task),
        ("serviceTask", BpmnElementType::ServiceTask),
        ("scriptTask", BpmnElementType::ScriptTask),
        ("userTask", BpmnElementType::UserTask),
        ("sendTask", BpmnElementType::SendTask),
        ("receiveTask", BpmnElementType::ReceiveTask),
        ("exclusiveGateway", BpmnElementType::ExclusiveGateway),
        ("parallelGateway", BpmnElementType::ParallelGateway),
        ("inclusiveGateway", BpmnElementType::InclusiveGateway),
        ("subProcess", BpmnElementType::SubProcess),
    ];

    for (tag, etype) in &element_types {
        let mut search_from = 0;
        while let Some(pos) = xml[search_from..].find(&format!("<{tag}")) {
            let abs = search_from + pos;
            let tag_end = xml[abs..].find('>').map(|p| abs + p).unwrap_or(xml.len());
            let tag_content = &xml[abs..tag_end + 1];

            let id = extract_attr_from_tag(tag_content, "id").unwrap_or_default();
            let name = extract_attr_from_tag(tag_content, "name");
            let runner = extract_attr_from_tag(tag_content, "implementation");
            let script = extract_attr_from_tag(tag_content, "script");

            if !id.is_empty() {
                elements.push(BpmnElement {
                    id, name, element_type: etype.clone(),
                    runner, script, condition: None, lane: None,
                    incoming: Vec::new(), outgoing: Vec::new(),
                    properties: BTreeMap::new(),
                });
            }
            search_from = tag_end + 1;
        }
    }

    // Parse sequence flows.
    let mut search_from = 0;
    while let Some(pos) = xml[search_from..].find("<sequenceFlow") {
        let abs = search_from + pos;
        let tag_end = xml[abs..].find('>').map(|p| abs + p).unwrap_or(xml.len());
        let tag_content = &xml[abs..tag_end + 1];

        let id = extract_attr_from_tag(tag_content, "id")
            .unwrap_or_else(|| format!("flow-{}", flows.len()));
        let source = extract_attr_from_tag(tag_content, "sourceRef").unwrap_or_default();
        let target = extract_attr_from_tag(tag_content, "targetRef").unwrap_or_default();

        if !source.is_empty() && !target.is_empty() {
            flows.push(SequenceFlow {
                id, source_ref: source, target_ref: target,
                condition: None, is_default: false,
            });
        }
        search_from = tag_end + 1;
    }

    Ok(BpmnProcess {
        id: process_id,
        name: process_name,
        elements,
        flows,
        source_platform: String::new(),
        vendor_extensions: BTreeMap::new(),
    })
}

// ════════════════════════════════════════════════════════════════════
// BPMN → ao-wge YAML conversion (optional)
// ════════════════════════════════════════════════════════════════════

/// Convert a parsed BPMN process into ao-wge YAML format.
/// This enables business users to design in BPMN and have the
/// workflow executed by ao-wge's native engine.
pub fn bpmn_to_wge_yaml(process: &BpmnProcess) -> String {
    let mut yaml = format!(
        "# Auto-generated from BPMN process: {}\nwfkind: dag\nname: {}\nnodes:\n",
        process.name, process.id,
    );

    // Build adjacency for depends_on.
    let mut incoming: HashMap<String, Vec<String>> = HashMap::new();
    for flow in &process.flows {
        incoming.entry(flow.target_ref.clone()).or_default()
            .push(flow.source_ref.clone());
    }

    for elem in &process.elements {
        match elem.element_type {
            BpmnElementType::StartEvent | BpmnElementType::EndEvent => continue,
            BpmnElementType::ExclusiveGateway | BpmnElementType::ParallelGateway
            | BpmnElementType::InclusiveGateway => continue,
            _ => {}
        }

        let name = elem.name.as_deref().unwrap_or(&elem.id);
        let runner = elem.runner.as_deref().unwrap_or("shell");
        let command = match elem.element_type {
            BpmnElementType::ScriptTask => elem.script.as_deref().unwrap_or("echo 'script task'"),
            BpmnElementType::UserTask => "echo 'user task — requires approval'",
            _ => "echo 'task placeholder'",
        };

        yaml.push_str(&format!("- id: {}\n", elem.id));
        yaml.push_str(&format!("  name: \"{}\"\n", name));
        yaml.push_str(&format!("  runner: {}\n", runner));
        yaml.push_str("  action:\n");
        yaml.push_str("    type: command\n");
        yaml.push_str(&format!("    command: \"{}\"\n", command.replace('"', "\\\"")));

        // Add depends_on from incoming flows (skip gateways/events).
        if let Some(sources) = incoming.get(&elem.id) {
            let deps: Vec<&String> = sources.iter()
                .filter(|s| process.elements.iter().any(|e| &e.id == *s && matches!(
                    e.element_type,
                    BpmnElementType::Task | BpmnElementType::ServiceTask
                    | BpmnElementType::ScriptTask | BpmnElementType::UserTask
                    | BpmnElementType::SendTask | BpmnElementType::ReceiveTask
                )))
                .collect();
            if !deps.is_empty() {
                yaml.push_str("  depends_on:\n");
                for d in deps {
                    yaml.push_str(&format!("  - {}\n", d));
                }
            }
        }
    }

    yaml
}

// ════════════════════════════════════════════════════════════════════
// BPMN process analysis
// ════════════════════════════════════════════════════════════════════

/// Analyze a BPMN process and return statistics.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BpmnAnalysis {
    pub process_id: String,
    pub process_name: String,
    pub total_elements: usize,
    pub tasks: usize,
    pub gateways: usize,
    pub events: usize,
    pub flows: usize,
    pub parallel_branches: usize,
    pub user_tasks: usize,
    pub has_subprocess: bool,
    /// Suggested ao-wge topology.
    pub suggested_topology: String,
}

pub fn analyze_bpmn(process: &BpmnProcess) -> BpmnAnalysis {
    let tasks = process.elements.iter().filter(|e| matches!(
        e.element_type,
        BpmnElementType::Task | BpmnElementType::ServiceTask
        | BpmnElementType::ScriptTask | BpmnElementType::UserTask
        | BpmnElementType::SendTask | BpmnElementType::ReceiveTask
    )).count();

    let gateways = process.elements.iter().filter(|e| matches!(
        e.element_type,
        BpmnElementType::ExclusiveGateway | BpmnElementType::ParallelGateway
        | BpmnElementType::InclusiveGateway
    )).count();

    let events = process.elements.iter().filter(|e| matches!(
        e.element_type,
        BpmnElementType::StartEvent | BpmnElementType::EndEvent
        | BpmnElementType::TimerEvent | BpmnElementType::MessageEvent
    )).count();

    let parallel_branches = process.elements.iter().filter(|e|
        e.element_type == BpmnElementType::ParallelGateway
    ).count();

    let user_tasks = process.elements.iter().filter(|e|
        e.element_type == BpmnElementType::UserTask
    ).count();

    let has_subprocess = process.elements.iter().any(|e|
        e.element_type == BpmnElementType::SubProcess
    );

    // Suggest topology based on BPMN complexity.
    let suggested = if has_subprocess || parallel_branches > 2 {
        "petri" // complex parallelism → Petri net
    } else if gateways > 0 {
        "dag" // branching → DAG
    } else {
        "dag" // simple sequence → DAG
    };

    BpmnAnalysis {
        process_id: process.id.clone(),
        process_name: process.name.clone(),
        total_elements: process.elements.len(),
        tasks, gateways, events, flows: process.flows.len(),
        parallel_branches, user_tasks, has_subprocess,
        suggested_topology: suggested.into(),
    }
}

// ════════════════════════════════════════════════════════════════════
// XML helpers
// ════════════════════════════════════════════════════════════════════

fn extract_attr(xml: &str, tag: &str, attr: &str) -> Option<String> {
    let tag_start = xml.find(&format!("<{tag}"))?;
    let tag_region = &xml[tag_start..];
    let tag_end = tag_region.find('>')?;
    extract_attr_from_tag(&tag_region[..tag_end + 1], attr)
}

fn extract_attr_from_tag(tag: &str, attr: &str) -> Option<String> {
    let patterns = [
        format!("{}=\"", attr),
        format!("{}='", attr),
    ];
    for pat in &patterns {
        if let Some(start) = tag.find(pat.as_str()) {
            let val_start = start + pat.len();
            let quote = if pat.ends_with('"') { '"' } else { '\'' };
            let val_end = tag[val_start..].find(quote)?;
            return Some(tag[val_start..val_start + val_end].to_string());
        }
    }
    None
}

// ════════════════════════════════════════════════════════════════════
// Tests
// ════════════════════════════════════════════════════════════════════

#[cfg(test)]
mod tests {
    use super::*;

    const ORDER_BPMN: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<definitions xmlns="http://www.omg.org/spec/BPMN/20100524/MODEL">
  <process id="order-fulfillment" name="Order Fulfillment">
    <startEvent id="start"/>
    <task id="validate" name="Validate Order"/>
    <parallelGateway id="fork"/>
    <task id="pick" name="Pick Items"/>
    <serviceTask id="invoice" name="Generate Invoice" implementation="db"/>
    <parallelGateway id="join"/>
    <userTask id="approve" name="Manager Approval"/>
    <task id="ship" name="Ship Order"/>
    <endEvent id="end"/>
    <sequenceFlow sourceRef="start" targetRef="validate"/>
    <sequenceFlow sourceRef="validate" targetRef="fork"/>
    <sequenceFlow sourceRef="fork" targetRef="pick"/>
    <sequenceFlow sourceRef="fork" targetRef="invoice"/>
    <sequenceFlow sourceRef="pick" targetRef="join"/>
    <sequenceFlow sourceRef="invoice" targetRef="join"/>
    <sequenceFlow sourceRef="join" targetRef="approve"/>
    <sequenceFlow sourceRef="approve" targetRef="ship"/>
    <sequenceFlow sourceRef="ship" targetRef="end"/>
  </process>
</definitions>"#;

    #[test]
    fn parse_bpmn() {
        let process = parse_bpmn_xml(ORDER_BPMN).unwrap();
        assert_eq!(process.id, "order-fulfillment");
        assert_eq!(process.name, "Order Fulfillment");
        assert_eq!(process.elements.len(), 9);
        assert_eq!(process.flows.len(), 9);
    }

    #[test]
    fn analyze_order_process() {
        let process = parse_bpmn_xml(ORDER_BPMN).unwrap();
        let analysis = analyze_bpmn(&process);
        assert_eq!(analysis.tasks, 5); // validate, pick, invoice, approve, ship
        assert_eq!(analysis.gateways, 2); // fork, join
        assert_eq!(analysis.events, 2); // start, end
        assert_eq!(analysis.parallel_branches, 2);
        assert_eq!(analysis.user_tasks, 1); // approve
    }

    #[test]
    fn convert_to_yaml() {
        let process = parse_bpmn_xml(ORDER_BPMN).unwrap();
        let yaml = bpmn_to_wge_yaml(&process);
        assert!(yaml.contains("wfkind: dag"));
        assert!(yaml.contains("name: order-fulfillment"));
        assert!(yaml.contains("id: validate"));
        assert!(yaml.contains("id: invoice"));
        assert!(yaml.contains("runner: db")); // from implementation attr
    }

    #[test]
    fn simple_sequence() {
        let xml = r#"<definitions><process id="simple" name="Simple">
            <startEvent id="s"/>
            <task id="a" name="Step A"/>
            <task id="b" name="Step B"/>
            <endEvent id="e"/>
            <sequenceFlow sourceRef="s" targetRef="a"/>
            <sequenceFlow sourceRef="a" targetRef="b"/>
            <sequenceFlow sourceRef="b" targetRef="e"/>
        </process></definitions>"#;
        let process = parse_bpmn_xml(xml).unwrap();
        assert_eq!(process.elements.len(), 4);
        assert_eq!(process.flows.len(), 3);

        let analysis = analyze_bpmn(&process);
        assert_eq!(analysis.suggested_topology, "dag");
        assert_eq!(analysis.parallel_branches, 0);
    }

    #[test]
    fn service_task_with_runner() {
        let xml = r#"<definitions><process id="p" name="P">
            <serviceTask id="t1" name="SAP Call" implementation="sap"/>
        </process></definitions>"#;
        let process = parse_bpmn_xml(xml).unwrap();
        assert_eq!(process.elements[0].runner.as_deref(), Some("sap"));
    }
}
