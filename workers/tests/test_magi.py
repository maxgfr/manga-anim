"""What Magi v2's own code (loaded from the Hugging Face Hub, see analyze.py) needs from the
locked packages. No model involved:

    workers/.venv/bin/python -m unittest discover -s workers/tests
"""

from __future__ import annotations

import unittest


class CharacterBank(unittest.TestCase):
    def test_pulp_assigns_characters_the_way_magi_calls_it(self):
        # assign_names_to_characters(): two crops, two names plus "none of the above".
        import pulp

        costs = [[0.9, 0.1, 0.75], [0.2, 0.8, 0.75]]
        cells = [(i, j) for i in range(2) for j in range(3)]
        problem = pulp.LpProblem("Optimal_Transport_Problem", pulp.LpMinimize)
        x = pulp.LpVariable.dicts("x", (c for c in cells), cat="Binary")
        problem += pulp.lpSum([costs[i][j] * x[(i, j)] for i, j in cells])
        for i in range(2):
            problem += pulp.lpSum([x[(i, j)] for j in range(3)]) == 1, f"Supply_{i}_Total_Assignment"
        problem.solve(pulp.PULP_CBC_CMD(msg=False))
        # Magi reads the pair back from the variable's name.
        chosen = [v.name.split("(")[1].split(")")[0].split(",") for v in problem.variables() if v.varValue]
        self.assertEqual(sorted((int(i), int(j[1:])) for i, j in chosen), [(0, 1), (1, 0)])


if __name__ == "__main__":
    unittest.main()
