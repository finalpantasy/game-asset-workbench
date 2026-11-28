# Path profiles

From this folder, run `python profile.py line.csv line.svg`. The CSV lists ordered x,y,z samples in meters with Y up. To close a loop, end the file with a copy of the starting point.

Read the plan from above and the elevation along the traveled distance. Both views preserve proportions, with the length and height range in feet above the plan.

- Output must be a new file.
- Tests: `python -B -m unittest -v test_profile`
