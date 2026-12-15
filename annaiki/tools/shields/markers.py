"""The western states' markers, each from its DOT's drawing (see trace.py).
Crops are page fractions; numeral boxes fractions of the crop."""

from trace import Layer, Marker

BLACK, WHITE = (0, 0, 0), (255, 255, 255)
# The guide sign green (FHWA's, as the viewer's panels paint it).
GREEN = (0, 111, 81)
# A drawing's black border, and the white blank it outlines.
OUTLINED = [Layer(BLACK, WHITE, blank=True), Layer(BLACK, BLACK)]

MARKERS = [
    # Nevada: NDOT Standard Sign Supplement (2006), GNV1-1, state highway
    # route marker for guide signs (12D numerals on the 32 x 36).
    Marker("US/NV/NDOT-GNV1-1.svg", "signs-us-nv/nv-4464.pdf", 2, (0.29, 0.225, 0.665, 0.535), OUTLINED, (0.03, 0.03, 0.97, 0.45)),
    # Idaho: ITD Supplement to the Standard Highway Signs (2026), p. 25, M1-5
    # state route guide sign assembly: the state's shape and IDAHO.
    Marker("US/ID/ITD-M1-5-guide.svg", "signs-us-id/SHSM_Supplement_2026-07.pdf", 25, (0.312, 0.508, 0.682, 0.797),
           [Layer(BLACK, WHITE, blank=True, close_pt=4), Layer(BLACK, BLACK)], (0.35, 0.05, 0.97, 0.56)),
    # Alaska: DOT&PF Alaska Sign Design Specifications (2026) p. 145, M1-5,
    # which a guide sign may carry as an inset: ALASKA, the Big Dipper and
    # the North Star in black on white within a black border (0.75 in, its
    # corners 1.5 in round, on the 24 in sign).
    Marker("US/AK/DOTPF-ASDS-M1-5.svg", "signs-us-ak/asda_2026.pdf", 145, (0.255, 0.152, 0.73, 0.52), [Layer(BLACK, BLACK)], (0.48, 0.25, 0.86, 0.74),
           frame=(1.5 / 24, 0.75 / 24), erase=[(0.905, 0.04, 0.985, 0.11)], dpi=600),
    # Arizona: ADOT Manual of Approved Signs, M1-5c and M1-5d (overhead and
    # guide signs, 1-2 and 3 digits), M1-5e (its LOOP freeways).
    Marker("US/AZ/ADOT-M1-5c.svg", "signs-us-az/m01-005c.pdf", 1, (0.287, 0.207, 0.769, 0.582), OUTLINED, (0.08, 0.2, 0.92, 0.85)),
    Marker("US/AZ/ADOT-M1-5d.svg", "signs-us-az/m01-005d.pdf", 1, (0.226, 0.223, 0.825, 0.598), OUTLINED, (0.05, 0.2, 0.95, 0.85)),
    Marker("US/AZ/ADOT-M1-5e.svg", "signs-us-az/m01-005e.pdf", 1, (0.226, 0.221, 0.825, 0.597), OUTLINED, (0.05, 0.3, 0.95, 0.9)),
    # Colorado: CDOT sign library, M1-5a with its added white border for
    # guide signs (1.00 in on the 36 in sign): the state flag's C.
    Marker("US/CO/CDOT-M1-5a-guide.svg", "signs-us-co/m1-5a-guide.pdf", 1, (0.412, 0.440, 0.588, 0.578),
           [Layer(BLACK, WHITE, blank=True, grow_pt=2.86), Layer((0, 37, 151), (0, 37, 151)), Layer((171, 0, 29), (171, 0, 29)),
            Layer((255, 215, 0), (255, 215, 0)), Layer(BLACK, BLACK)], (0.05, 0.5, 0.95, 0.97), hairline_pt=0.3),
]
