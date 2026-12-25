"""Explicit repeated race test, not automatically run by unittest discovery."""
import sys
import unittest
from test_wait import WaitSignal
NAMES=("test_concurrent_distinct_votes_stale_revision_then_explicit_retry",
       "test_cancel_vs_signal_transaction_winner","test_expire_vs_cancel_at_exclusive_deadline",
       "test_expiry_vs_cancel_and_finance_signal_at_exact_deadline","test_concurrent_exact_signal_replay_same_receipt_once")
if __name__=="__main__":
    repeats=20
    suite=unittest.TestSuite(WaitSignal(name) for _ in range(repeats) for name in NAMES)
    result=unittest.TextTestRunner(verbosity=1).run(suite)
    print(f"Actual separate-process race methods={len(NAMES)} repeats={repeats} attempts={result.testsRun}, failures={len(result.failures)} errors={len(result.errors)}")
    sys.exit(0 if result.wasSuccessful() else 1)
