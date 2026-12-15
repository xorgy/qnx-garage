import unittest

from cip import geo
from cip.config import Area


def trip() -> Area:
    """North 2 km, then east 2 km; and back the same way."""
    there = [(-84.5, 43.0), (-84.5, 43.009), (-84.5, 43.018), (-84.4755, 43.018)]
    return Area("trip", (-84.501, 42.999, -84.475, 43.019), 0.0, lines=[there, there[::-1]], corridor=150.0, reach=1000.0)


class Trip(unittest.TestCase):
    def test_simplify_keeps_corners(self):
        line = [(-84.5, 43.0 + i * 0.001) for i in range(10)] + [(-84.5 + i * 0.001, 43.009) for i in range(1, 10)]
        self.assertEqual(geo.simplify(line, 5.0), [line[0], line[9], line[-1]])

    def test_sites_within_the_corridor(self):
        a = trip()
        self.assertTrue(a.contains(-84.5005, 43.005))  # 40 m off
        self.assertFalse(a.contains(-84.498, 43.005))  # 160 m off
        self.assertFalse(a.contains(-84.48, 43.005))  # in the box, far off the trip

    def test_on_route_either_way(self):
        a = trip()
        self.assertTrue(a.on_route((-84.5, 43.005), 0.0))
        self.assertTrue(a.on_route((-84.5, 43.005), 180.0))
        # Across the trip, not along it.
        self.assertFalse(a.on_route((-84.5, 43.005), 90.0))
        self.assertFalse(a.on_route((-84.499, 43.005), 0.0))


if __name__ == "__main__":
    unittest.main()
