import pathlib
import sys

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent.parent))

import pytest

from bookings import free_slots


def test_simple_and_cleanup():
    assert free_slots([("10:00", "11:00")], "08:00", "18:00", 30) == [("08:00", "10:00"), ("11:05", "18:00")]


def test_empty_day():
    assert free_slots([], "08:00", "18:00", 1) == [("08:00", "18:00")]


def test_overlap_nested_unsorted():
    b = [("13:00", "14:00"), ("09:00", "12:00"), ("10:00", "10:30"), ("11:30", "12:30")]
    copy = list(b)
    assert free_slots(b, "08:00", "18:00", 10) == [("08:00", "09:00"), ("12:35", "13:00"), ("14:05", "18:00")]
    assert b == copy


def test_exact_minimum_length():
    b = [("08:00", "09:00"), ("09:35", "10:00")]
    assert free_slots(b, "08:00", "10:30", 30) == [("09:05", "09:35")]
    assert free_slots(b, "08:00", "10:30", 31) == []


def test_adjacent_and_during_cleanup():
    b = [("08:00", "09:00"), ("09:00", "10:00"), ("10:03", "11:00")]
    assert free_slots(b, "08:00", "12:00", 1) == [("11:05", "12:00")]


def test_outside_hours():
    b = [("06:00", "08:30"), ("17:50", "19:00"), ("05:00", "06:00"), ("20:00", "21:00")]
    assert free_slots(b, "08:00", "18:00", 5) == [("08:35", "17:50")]


def test_cleanup_reaches_into_opening():
    assert free_slots([("07:00", "07:58")], "08:00", "09:00", 1) == [("08:03", "09:00")]


def test_over_midnight_and_empty_booking():
    assert free_slots([("16:00", "02:00"), ("10:00", "10:00")], "08:00", "18:00", 5) == [("08:00", "16:00")]


@pytest.mark.parametrize("args", [("08:00", "18:00", 0), ("08:00", "08:00", 5), ("10:00", "09:00", 5)])
def test_errors(args):
    with pytest.raises(ValueError):
        free_slots([], *args)
