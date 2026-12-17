//! A weather-route search (`isochrone::Exploration`) as bytes, every value as it was in memory, so the
//! fronts, the best way and any alternative picked on them come out the same on another device.

use super::bin::{self, Reader, Writer};
use crate::geo::LatLon;
use crate::routing::isochrone::{Exploration, Nearest, RouteResult, TreeNode};
use chrono::Duration;

fn put_latlon(w: &mut Writer, p: &LatLon) {
    w.f64(p.lat);
    w.f64(p.lon);
}

fn get_latlon(r: &mut Reader) -> Option<LatLon> {
    let (lat, lon) = (r.f64()?, r.f64()?);
    (lat.is_finite() && lon.is_finite() && (-90.0..=90.0).contains(&lat)).then(|| LatLon::new(lat, lon))
}

fn put_duration(w: &mut Writer, d: Duration) {
    w.i64(d.num_seconds());
    w.u32(d.subsec_nanos().unsigned_abs());
    w.u8((d.subsec_nanos() < 0) as u8);
}

fn get_duration(r: &mut Reader) -> Option<Duration> {
    let s = r.i64()?;
    let n = r.u32()? as i64;
    let neg = r.u8()? != 0;
    if n >= 1_000_000_000 || s.abs() > 10 * 365 * 86_400 {
        return None;
    }
    Some(Duration::seconds(s) + Duration::nanoseconds(if neg { -n } else { n }))
}

/// The search as one gzipped entry.
pub fn encode(ex: &Exploration) -> Vec<u8> {
    let mut w = Writer::default();
    put_latlon(&mut w, &ex.start);
    put_latlon(&mut w, &ex.dest);
    w.time(ex.depart);
    put_duration(&mut w, ex.lead);
    put_duration(&mut w, ex.step);
    w.u32(ex.tree.len() as u32);
    for t in &ex.tree {
        w.node(&t.node);
        w.u32(t.parent.map_or(u32::MAX, |p| p as u32));
    }
    w.u32(ex.fronts.len() as u32);
    for (f, j) in ex.fronts.iter().zip(&ex.joins) {
        w.u32(f.len() as u32);
        for i in f {
            w.u32(*i as u32);
        }
        w.u32(j.len() as u32);
        for b in j {
            w.u8(*b as u8);
        }
    }
    match &ex.arrived {
        Some(r) => {
            w.u8(1);
            w.path(&r.nodes);
            w.time(r.arrival);
            w.f64(r.distance_nm);
            w.f64(r.direct_nm);
            w.f64(r.motor_hours);
            w.u32(r.isochrones.len() as u32);
            for line in &r.isochrones {
                w.u32(line.len() as u32);
                for p in line {
                    put_latlon(&mut w, p);
                }
            }
        }
        None => w.u8(0),
    }
    match ex.horizon {
        Some(t) => {
            w.u8(1);
            w.time(t);
        }
        None => w.u8(0),
    }
    w.u8(ex.stalled as u8);
    match &ex.nearest {
        Some(n) => {
            w.u8(1);
            w.u32(n.index as u32);
            w.f64(n.remaining_nm);
            w.f64(n.start_nm);
        }
        None => w.u8(0),
    }
    bin::deflate(&w.buf)
}

/// The search in `bytes`, or `None` when they are not one, are forged (an index out of the tree, a node
/// whose parent comes after it), or pass the limits.
pub fn decode(bytes: &[u8]) -> Option<Exploration> {
    let raw = bin::inflate(bytes, bin::MAX_INFLATED)?;
    let mut r = Reader::new(&raw);
    let start = get_latlon(&mut r)?;
    let dest = get_latlon(&mut r)?;
    let depart = r.time()?;
    let lead = get_duration(&mut r)?;
    let step = get_duration(&mut r)?;
    let n = r.count(bin::MAX_NODES, bin::NODE_BYTES + 4)?;
    let mut tree = Vec::with_capacity(n);
    for i in 0..n {
        let node = r.node()?;
        let p = r.u32()?;
        // Parents come first: no loops, no index out of the tree.
        let parent = match p {
            u32::MAX => None,
            p if (p as usize) < i => Some(p as usize),
            _ => return None,
        };
        tree.push(TreeNode { node, parent });
    }
    let nf = r.count(bin::MAX_NODES, 8)?;
    let (mut fronts, mut joins) = (Vec::with_capacity(nf), Vec::with_capacity(nf));
    for _ in 0..nf {
        let k = r.count(bin::MAX_NODES, 4)?;
        let f: Vec<usize> = (0..k).map(|_| r.u32().map(|x| x as usize).filter(|x| *x < n)).collect::<Option<_>>()?;
        let k = r.count(bin::MAX_NODES, 1)?;
        let j: Vec<bool> = (0..k).map(|_| r.u8().map(|b| b != 0)).collect::<Option<_>>()?;
        fronts.push(f);
        joins.push(j);
    }
    let arrived = match r.u8()? {
        0 => None,
        _ => {
            let nodes = r.path()?;
            if nodes.is_empty() {
                return None;
            }
            let arrival = r.time()?;
            let (distance_nm, direct_nm, motor_hours) = (r.f64()?, r.f64()?, r.f64()?);
            let k = r.count(bin::MAX_NODES, 4)?;
            let mut isochrones = Vec::with_capacity(k);
            for _ in 0..k {
                let m = r.count(bin::MAX_NODES, 16)?;
                isochrones.push((0..m).map(|_| get_latlon(&mut r)).collect::<Option<Vec<_>>>()?);
            }
            Some(RouteResult { nodes, arrival, distance_nm, direct_nm, isochrones, motor_hours })
        }
    };
    let horizon = match r.u8()? {
        0 => None,
        _ => Some(r.time()?),
    };
    let stalled = r.u8()? != 0;
    let nearest = match r.u8()? {
        0 => None,
        _ => {
            let index = r.u32()? as usize;
            if index >= n {
                return None;
            }
            Some(Nearest { index, remaining_nm: r.f64()?, start_nm: r.f64()? })
        }
    };
    r.done().then_some(Exploration { start, dest, depart, lead, step, tree, fronts, joins, arrived, horizon, stalled, nearest })
}

/// Paths (a model's best way, the alternatives picked) as one gzipped entry.
pub fn encode_paths(paths: &[&[crate::routing::isochrone::Node]]) -> Vec<u8> {
    let mut w = Writer::default();
    w.u32(paths.len() as u32);
    for p in paths {
        w.path(p);
    }
    bin::deflate(&w.buf)
}

pub fn decode_paths(bytes: &[u8]) -> Option<Vec<Vec<crate::routing::isochrone::Node>>> {
    let raw = bin::inflate(bytes, bin::MAX_INFLATED)?;
    let mut r = Reader::new(&raw);
    let n = r.count(256, 4)?;
    let out = (0..n).map(|_| r.path()).collect::<Option<Vec<_>>>()?;
    r.done().then_some(out)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::routing::isochrone::Node;
    use chrono::{TimeZone, Utc};

    pub fn node(i: usize) -> Node {
        Node {
            pos: LatLon::new(47.0 + i as f64 / 7.0, -4.0 - i as f64 / 11.0),
            time: Utc.timestamp_opt(1_780_000_000 + i as i64 * 1800, 7 * i as u32).unwrap(),
            cog: 10.0 / (i as f64 + 3.0),
            sog_kn: 5.5 + 1.0 / 3.0,
            heading: 12.0,
            tws_kn: 14.0 + i as f64 / 9.0,
            twd: 300.0,
            motoring: i.is_multiple_of(3),
            current: (0.1 / 3.0, -0.2),
        }
    }

    pub fn exploration(arrives: bool) -> Exploration {
        let tree: Vec<TreeNode> = (0..9).map(|i| TreeNode { node: node(i), parent: i.checked_sub(1) }).collect();
        let path: Vec<Node> = tree.iter().map(|t| t.node.clone()).collect();
        Exploration {
            start: path[0].pos,
            dest: path[8].pos,
            depart: path[0].time,
            lead: Duration::minutes(20),
            step: Duration::seconds(1800) + Duration::nanoseconds(5),
            tree,
            fronts: vec![vec![1, 2], vec![3, 4, 5]],
            joins: vec![vec![true], vec![false, true]],
            arrived: arrives.then(|| RouteResult { nodes: path.clone(), arrival: path[8].time, distance_nm: 40.0 / 3.0, direct_nm: 12.0, isochrones: vec![vec![path[1].pos, path[2].pos]], motor_hours: 1.5 }),
            horizon: (!arrives).then_some(path[8].time),
            stalled: !arrives,
            nearest: (!arrives).then_some(Nearest { index: 7, remaining_nm: 2.0 / 3.0, start_nm: 30.0 }),
        }
    }

    fn same_node(a: &Node, b: &Node) -> bool {
        a.pos.lat.to_bits() == b.pos.lat.to_bits()
            && a.pos.lon.to_bits() == b.pos.lon.to_bits()
            && a.time == b.time
            && a.cog.to_bits() == b.cog.to_bits()
            && a.sog_kn.to_bits() == b.sog_kn.to_bits()
            && a.tws_kn.to_bits() == b.tws_kn.to_bits()
            && a.motoring == b.motoring
            && a.current == b.current
    }

    #[test]
    fn a_search_comes_back_to_the_bit() {
        for arrives in [true, false] {
            let ex = exploration(arrives);
            let back = decode(&encode(&ex)).expect("decodes");
            assert!(ex.tree.iter().zip(&back.tree).all(|(a, b)| same_node(&a.node, &b.node) && a.parent == b.parent));
            assert_eq!((back.fronts, back.joins), (ex.fronts.clone(), ex.joins.clone()));
            assert_eq!((back.lead, back.step, back.depart, back.horizon, back.stalled), (ex.lead, ex.step, ex.depart, ex.horizon, ex.stalled));
            assert_eq!(back.nearest, ex.nearest);
            assert_eq!(back.arrived.as_ref().map(|r| (r.arrival, r.distance_nm.to_bits(), r.isochrones.clone())), ex.arrived.as_ref().map(|r| (r.arrival, r.distance_nm.to_bits(), r.isochrones.clone())));
        }
    }

    #[test]
    fn a_tree_that_loops_is_refused() {
        let mut ex = exploration(true);
        ex.tree[2].parent = Some(5);
        assert!(decode(&encode(&ex)).is_none());
        let mut ex = exploration(true);
        ex.fronts[0][0] = 99;
        assert!(decode(&encode(&ex)).is_none());
        let bytes = encode(&exploration(true));
        let raw = bin::inflate(&bytes, 1 << 30).unwrap();
        assert!(decode(&bin::deflate(&raw[..raw.len() - 3])).is_none(), "truncated");
    }

    #[test]
    fn paths_come_back() {
        let a: Vec<Node> = (0..4).map(node).collect();
        let b: Vec<Node> = (2..3).map(node).collect();
        let back = decode_paths(&encode_paths(&[&a, &b])).unwrap();
        assert_eq!(back.len(), 2);
        assert!(back[0].iter().zip(&a).all(|(x, y)| same_node(x, y)));
    }
}
