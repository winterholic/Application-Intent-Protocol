//! Tears down a worker and everything it started.
//!
//! `Child::kill` only signals the direct child. An extension can `fork`, `setsid` and outlive it,
//! so the worker is started as its own process-group leader and the whole tree is signalled while
//! that leader PID is still owned and unreaped:
//! first descendants still reachable through parent-pid links (including children that called
//! `setsid`), then the group. Linux with a configured cgroup additionally uses `cgroup.kill` to
//! reach orphaned descendants; without it, detached orphans are outside this tree walk.
//!
//! Limit: a descendant that was already orphaned (double-fork daemon re-parented to init) before
//! teardown starts has no parent link left to follow. `Isolation::None` therefore does not promise
//! recovery of detached descendants after their parent exits. Linux cgroup kill covers them;
//! MacSandbox denies `process-fork`, and Bubblewrap runs in its own PID namespace.

#[cfg(unix)]
mod imp {
    use std::collections::{HashMap, HashSet};

    const MAX_ROUNDS: usize = 10;

    fn process_table() -> HashMap<i32, i32> {
        let Ok(output) = std::process::Command::new("ps").args(["-A", "-o", "pid=,ppid=,stat="]).output() else {
            return HashMap::new();
        };
        let mut parent_of = HashMap::new();
        for line in String::from_utf8_lossy(&output.stdout).lines() {
            let mut fields = line.split_whitespace();
            let (pid, ppid, stat) = (fields.next().map(str::parse::<i32>), fields.next().map(str::parse::<i32>), fields.next());
            // A zombie is already dead and only waits for its parent to reap it.
            if let (Some(Ok(pid)), Some(Ok(ppid)), Some(stat)) = (pid, ppid, stat) {
                if !stat.starts_with('Z') {
                    parent_of.insert(pid, ppid);
                }
            }
        }
        parent_of
    }

    fn descendants(root: i32, parent_of: &HashMap<i32, i32>) -> Vec<i32> {
        // Index the process snapshot once. Repeated whole-table scans
        // during cleanup can stall unrelated work on a busy host.
        let mut children: HashMap<i32, Vec<i32>> = HashMap::new();
        for (&pid, &ppid) in parent_of {
            children.entry(ppid).or_default().push(pid);
        }
        let mut found = Vec::new();
        let mut seen: HashSet<i32> = HashSet::from([root]);
        let mut frontier = vec![root];
        while let Some(parent) = frontier.pop() {
            if let Some(branch) = children.get(&parent) {
                for &pid in branch {
                    if seen.insert(pid) {
                        found.push(pid);
                        frontier.push(pid);
                    }
                }
            }
        }
        found
    }

    /// Signals `root`, its process group, and every descendant reachable through parent links.
    /// `root` must be an unreaped process-group leader created with `process_group(0)`.
    pub(crate) fn kill_tree(root: u32) {
        let Ok(root) = i32::try_from(root) else { return };
        if root <= 1 {
            return;
        }
        for _ in 0..MAX_ROUNDS {
            let table = process_table();
            let mut victims = descendants(root, &table);
            victims.push(root);
            let known: HashSet<i32> = victims.iter().copied().collect();
            // Freeze first so a process cannot fork between the scan and the kill.
            for pid in &victims {
                unsafe { libc::kill(*pid, libc::SIGSTOP) };
            }
            let late = descendants(root, &process_table());
            for pid in late.iter().filter(|pid| !known.contains(*pid)) {
                unsafe { libc::kill(*pid, libc::SIGSTOP) };
            }
            unsafe { libc::killpg(root, libc::SIGKILL) };
            for pid in victims.iter().chain(late.iter()) {
                unsafe { libc::kill(*pid, libc::SIGKILL) };
            }
            if descendants(root, &process_table()).is_empty() {
                break;
            }
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn indexed_tree_walk_visits_only_reachable_processes_once() {
            let table = HashMap::from([(2, 3), (3, 2), (4, 2), (5, 4), (6, 1), (7, 6)]);
            let mut found = descendants(2, &table);
            found.sort_unstable();
            assert_eq!(found, vec![3, 4, 5]);
            assert!(descendants(99, &table).is_empty());
        }

        #[test]
        fn indexed_tree_walk_handles_deep_and_wide_process_snapshots() {
            let mut table: HashMap<i32, i32> = (3..=4096).map(|pid| (pid, pid - 1)).collect();
            table.extend((4097..=8192).map(|pid| (pid, 2)));
            table.extend((8193..=12288).map(|pid| (pid, 1)));
            let found = descendants(2, &table);
            assert_eq!(found.len(), 8190);
            assert_eq!(found.iter().copied().collect::<HashSet<_>>().len(), 8190);
            assert!(found.iter().all(|pid| (3..=8192).contains(pid)));
        }
    }
}

#[cfg(unix)]
pub(crate) use imp::kill_tree;

#[cfg(not(unix))]
pub(crate) fn kill_tree(_root: u32) {}
