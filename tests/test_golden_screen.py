import pytest
from golden_screen import CellRect, assert_frame


@pytest.fixture
def monitor_content() -> CellRect:
    return CellRect(x=1, y=1, cols=2, rows=1)


@pytest.fixture
def compare_frame(tmp_path):
    def compare(
        middle: str, *, name: str = 'monitor_fixture', ignore_styles_in: CellRect | None = None,
        footer: str = r'\x1b[0m────',
    ) -> None:
        header = '# golden-screen v1 cols=4 rows=3\n────\n'
        expected = header + r'\x1b[38;2;128;128;128m│\x1b[1;91m界\x1b[0m│' + '\n' + r'\x1b[0m────' + '\n'
        (tmp_path / f'{name}.screen').write_text(expected, encoding='utf-8')
        assert_frame(name, header + middle + '\n' + footer + '\n', golden_dir=tmp_path,
                     ignore_styles_in=ignore_styles_in)

    return compare


def test_golden_allows_style_changes_in_monitor_content(compare_frame, monitor_content: CellRect) -> None:
    compare_frame(r'\x1b[38;2;128;128;128m│\x1b[0;91m\x1b[40m界\x1b[0m│', ignore_styles_in=monitor_content)


def test_golden_rejects_glyph_changes_in_monitor_content(compare_frame, monitor_content: CellRect) -> None:
    with pytest.raises(AssertionError, match=r'first differing cell: column 1: expected .界., actual .字.'):
        compare_frame(r'\x1b[38;2;128;128;128m│\x1b[0;91m字\x1b[0m│', ignore_styles_in=monitor_content)


def test_golden_rejects_style_changes_on_monitor_border(compare_frame, monitor_content: CellRect) -> None:
    with pytest.raises(AssertionError, match=r'column 0: style differs'):
        compare_frame(r'\x1b[38;2;192;192;192m│\x1b[0;91m界\x1b[0m│', ignore_styles_in=monitor_content)


def test_golden_rejects_monitor_style_carrying_into_chrome(compare_frame, monitor_content: CellRect) -> None:
    with pytest.raises(AssertionError, match=r'column 3: style differs'):
        compare_frame(r'\x1b[38;2;128;128;128m│\x1b[0;91m界│', ignore_styles_in=monitor_content)


def test_golden_rejects_style_changes_below_monitor_content(compare_frame, monitor_content: CellRect) -> None:
    with pytest.raises(AssertionError, match=r'(?s)screen row: 2.*column 1: style differs'):
        compare_frame(r'\x1b[38;2;128;128;128m│\x1b[0;91m界\x1b[0m│', ignore_styles_in=monitor_content,
                      footer=r'\x1b[0m─\x1b[40m─\x1b[0m──')


def test_golden_rejects_style_changes_in_non_monitor_scene(compare_frame) -> None:
    with pytest.raises(AssertionError, match='same glyphs, styles'):
        compare_frame(r'\x1b[38;2;128;128;128m│\x1b[0;91m界\x1b[0m│', name='files_fixture')
