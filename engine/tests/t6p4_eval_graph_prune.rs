//! T6-P4 item 2: a save that removes a lossy constraint network's parameter
//! also removes the evaluation-graph node whose expression that parameter is,
//! with every edge that starts or ends at it. The rest of the graph keeps its
//! nodes and is renumbered as the reference application renumbers it, and the
//! saved DXF names no missing object.

use codec::objects::{
    AssocAction, AssocDependency, Assoc2dConstraintGroup, AssociativeData, AssociativeObject,
    BlockConstraintParameter, BlockEvaluationEdge, BlockEvaluationGraph, BlockEvaluationNode,
    BlockLinearConstraintParameter, DynamicBlockData, DynamicBlockObject, ObjectType,
};
use codec::types::Handle;
use codec::{CadDocument, DxfWriter};
use std::collections::HashSet;

struct Fixture {
    doc: CadDocument,
    graph: Handle,
    kept_a: Handle,
    lost: Handle,
    kept_c: Handle,
    kept_d: Handle,
}

fn edge(id: i32, source: i32, destination: i32, outgoing: [i32; 5]) -> BlockEvaluationEdge {
    BlockEvaluationEdge {
        id,
        next_id: 0,
        incoming_edge: 1,
        source_node: source,
        destination_node: destination,
        outgoing_edges: outgoing,
    }
}

fn node(id: i32, expression: Handle, node_data: [i32; 4]) -> BlockEvaluationNode {
    BlockEvaluationNode {
        id,
        edge_flags: 32,
        next_id: id + 2,
        expression,
        node_data,
        active_cycles: None,
    }
}

/// A network whose horizontal constraint parameter (`lost`) is a graph node's
/// expression. The graph has four nodes: A (kept), B (lost), C (kept) and D
/// (kept), with edges A->B, B->C, C->A and D->A.
fn fixture() -> Fixture {
    let mut doc = CadDocument::new();
    let named = doc.header.named_objects_dict_handle;

    let network = doc.allocate_handle();
    doc.objects.insert(
        network,
        ObjectType::Associative(AssociativeObject {
            handle: network,
            owner: named,
            dxf_name: "ASSOC2DCONSTRAINTGROUP".to_string(),
            cpp_class_name: "AcDbAssoc2dConstraintGroup".to_string(),
            data: AssociativeData::ConstraintGroup(Assoc2dConstraintGroup {
                action: AssocAction {
                    class_version: 2,
                    ..Default::default()
                },
                version: 2,
                ..Default::default()
            }),
            ..Default::default()
        }),
    );
    let dependency = doc.allocate_handle();
    doc.objects.insert(
        dependency,
        ObjectType::Associative(AssociativeObject {
            handle: dependency,
            owner: network,
            dxf_name: "ASSOCDEPENDENCY".to_string(),
            cpp_class_name: "AcDbAssocDependency".to_string(),
            data: AssociativeData::Dependency(AssocDependency::default()),
            ..Default::default()
        }),
    );
    doc.lossy_constraint_networks = vec![network];

    let graph = doc.allocate_handle();
    let expression = |doc: &mut CadDocument, name: &str| {
        let handle = doc.allocate_handle();
        let mut object = DynamicBlockObject::new(name, "AcDbBlockElement");
        object.handle = handle;
        object.owner = graph;
        doc.objects.insert(handle, ObjectType::DynamicBlock(object));
        handle
    };
    let kept_a = expression(&mut doc, "BLOCKLINEARPARAMETER");
    let kept_c = expression(&mut doc, "BLOCKLINEARGRIP");
    let kept_d = expression(&mut doc, "BLOCKLINEARPARAMETER");

    let lost = doc.allocate_handle();
    doc.objects.insert(
        lost,
        ObjectType::DynamicBlock(DynamicBlockObject {
            handle: lost,
            owner: named,
            dxf_name: "BLOCKHORIZONTALCONSTRAINTPARAMETER".to_string(),
            cpp_class_name: "AcDbBlockHorizontalConstraintParameter".to_string(),
            data: DynamicBlockData::HorizontalConstraintParameter(BlockLinearConstraintParameter {
                constraint: BlockConstraintParameter {
                    dependency,
                    ..Default::default()
                },
                ..Default::default()
            }),
            ..Default::default()
        }),
    );

    // Node slots as the reference application keeps them: first and last
    // incoming edge, then first and last outgoing edge.
    let nodes = vec![
        node(0, kept_a, [2, 3, 0, 0]),
        node(1, lost, [0, 0, 1, 1]),
        node(2, kept_c, [1, 1, 2, 2]),
        node(3, kept_d, [-1, -1, 3, 3]),
    ];
    let edges = vec![
        edge(0, 0, 1, [-1, 1, -1, -1, -1]),
        edge(1, 1, 2, [2, -1, -1, -1, -1]),
        edge(2, 2, 0, [3, 1, -1, -1, -1]),
        edge(3, 3, 0, [-1, -1, -1, -1, -1]),
    ];
    let mut graph_object = DynamicBlockObject::new("ACAD_EVALUATION_GRAPH", "AcDbEvalGraph");
    graph_object.handle = graph;
    graph_object.owner = named;
    graph_object.data = DynamicBlockData::EvaluationGraph(BlockEvaluationGraph {
        first_node_id: 4,
        first_node_id_copy: 4,
        nodes,
        edges,
    });
    doc.objects.insert(graph, ObjectType::DynamicBlock(graph_object));

    Fixture {
        doc,
        graph,
        kept_a,
        lost,
        kept_c,
        kept_d,
    }
}

fn graph_of(doc: &CadDocument, graph: Handle) -> &BlockEvaluationGraph {
    match doc.objects.get(&graph) {
        Some(ObjectType::DynamicBlock(object)) => match &object.data {
            DynamicBlockData::EvaluationGraph(value) => value,
            other => panic!("not a graph: {other:?}"),
        },
        other => panic!("graph missing: {other:?}"),
    }
}

/// Handles the DXF text refers to in pointer groups (330-369) that no record
/// defines (group 5) in the same file.
fn dangling_handles(dxf: &str) -> Vec<String> {
    let lines: Vec<&str> = dxf.lines().collect();
    let pairs: Vec<(&str, &str)> = lines
        .chunks_exact(2)
        .map(|pair| (pair[0].trim(), pair[1].trim()))
        .collect();
    let defined: HashSet<String> = pairs
        .iter()
        .filter(|(code, _)| *code == "5")
        .map(|(_, value)| value.to_ascii_uppercase())
        .collect();
    pairs
        .iter()
        .filter(|(code, value)| {
            code.parse::<i32>().is_ok_and(|c| (330..=369).contains(&c))
                && !value.is_empty()
                && *value != "0"
                && !defined.contains(&value.to_ascii_uppercase())
        })
        .map(|(_, value)| value.to_ascii_uppercase())
        .collect()
}

fn dxf_text(doc: &CadDocument) -> String {
    let bytes = DxfWriter::new(doc).write_to_vec().expect("write DXF");
    String::from_utf8(bytes).expect("DXF is text")
}

#[test]
fn a_removed_expression_takes_its_node_and_edges_and_the_rest_is_renumbered() {
    let fixture = fixture();
    let mut copy = fixture.doc.clone();
    let report = copy.prune_for_save();
    assert_eq!(report.networks, 1);
    assert!(!copy.objects.contains_key(&fixture.lost));

    let graph = graph_of(&copy, fixture.graph);
    let ids: Vec<i32> = graph.nodes.iter().map(|node| node.id).collect();
    assert_eq!(ids, vec![0, 1, 2], "the kept nodes are renumbered from 0");
    let expressions: Vec<Handle> = graph.nodes.iter().map(|node| node.expression).collect();
    assert_eq!(expressions, vec![fixture.kept_a, fixture.kept_c, fixture.kept_d]);

    let edges: Vec<(i32, i32, i32)> = graph
        .edges
        .iter()
        .map(|edge| (edge.id, edge.source_node, edge.destination_node))
        .collect();
    assert_eq!(edges, vec![(0, 1, 0), (1, 2, 0)], "the edges at the lost node are gone");
    assert_eq!(
        graph.edges[0].outgoing_edges,
        [1, -1, -1, -1, -1],
        "a surviving edge slot follows its new id; a removed one is -1"
    );

    assert_eq!(graph.nodes[0].node_data, [0, 1, -1, -1], "A: incoming 0 and 1");
    assert_eq!(graph.nodes[1].node_data, [-1, -1, 0, 0], "C: outgoing 0");
    assert_eq!(graph.nodes[2].node_data, [-1, -1, 1, 1], "D: outgoing 1");

    assert!(dangling_handles(&dxf_text(&copy)).is_empty());
}

#[test]
fn the_open_drawing_keeps_every_node_and_edge() {
    let fixture = fixture();
    let mut copy = fixture.doc.clone();
    copy.prune_for_save();
    assert_eq!(graph_of(&fixture.doc, fixture.graph).nodes.len(), 4);
    assert_eq!(graph_of(&fixture.doc, fixture.graph).edges.len(), 4);
    assert!(fixture.doc.objects.contains_key(&fixture.lost));
    assert_eq!(graph_of(&copy, fixture.graph).nodes.len(), 3);
}

#[test]
fn a_graph_without_a_removed_expression_is_unchanged() {
    let mut fixture = fixture();
    fixture.doc.lossy_constraint_networks.clear();
    let before = graph_of(&fixture.doc, fixture.graph).clone();
    let mut copy = fixture.doc.clone();
    assert_eq!(copy.prune_for_save().notice(), None);
    assert_eq!(graph_of(&copy, fixture.graph), &before);
}
