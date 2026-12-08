# Текстуры DDS и проверка RLE

Ресурсы `_IMG` (`0x00B2D882`) и `_ADS` (`0x8FFB80F6`) содержат DDS. Заголовок DDS занимает 128 байт вместе с сигнатурой. Числовые поля little-endian.

| Смещение | Размер, байт | Поле |
| --- | --- | --- |
| 0 | 4 | ASCII `DDS ` |
| 4 | 4 | Размер структуры заголовка, 124 |
| 8 | 4 | Флаги, включая наличие шага строк |
| 12, 16 | По 4 | Высота, ширина |
| 20 | 4 | Шаг строки для несжатого изображения или размер верхнего уровня для блокового |
| 28 | 4 | Число mip-уровней |
| 76 | 4 | Размер `DDS_PIXELFORMAT`, 32 |
| 80, 84, 88 | По 4 | Флаги формата, FourCC, глубина несжатого пикселя в битах |
| 92, 96, 100, 104 | По 4 | Битовые маски компонентов R, G, B, A |
| 112 | 4 | Флаги поверхностей, в том числе наличие граней кубической карты |
| 128 | Переменный | Байты поверхностей |

## Mip-уровни и форматы

В пределах поверхности уровни идут от большего к меньшему. Размеры следующего уровня делятся пополам с округлением вниз и ограничиваются одним пикселем. Для кубической карты полный набор уровней одной грани предшествует следующей грани.

DXT1 (BC1) занимает 8 байт на блок 4×4. DXT3 (BC2) и DXT5 (BC3) занимают 16 байт. Уровень меньше блока всё равно хранит один блок. При декодировании лишние пиксели по краю обрезаются. У BC1 есть режим с прозрачным цветом, у BC2 альфа записана отдельно четырьмя битами на пиксель, у BC3 она выбирается из палитры по трёхбитному индексу.

Парсер возвращает срезы исходных уровней. Для RGBA/BGRA/BGRX, L8, A8L8, V8U8, Q8W8V8U8 и A16B16G16R16F шаг рассчитывается по формату. На верхнем несжатом уровне учитывается больший шаг строки, если он указан в DDS. При экспорте знаковые компоненты сдвигаются в диапазон RGBA8, а float-компоненты ограничиваются диапазоном 0…1. Это представление для просмотра. Загрузчик GPU может использовать исходный формат и срезы.

## Проверка на установке

Из 55 638 ресурсов указанных типов 55 486 разобраны как DDS, ещё 152 содержат только один нулевой байт и распознаются как заглушки. Объёмные DDS и заголовки DX10 пока не поддерживаются, в проверенных ресурсах эти варианты не встретились.

Публичные материалы по CAS этой версии игры описывают DDS с DXT1, DXT3 и DXT5. [Mod The Sims — сжатие DDS для частей CAS](https://modthesims.info/wiki.php?title=Sims_3%3ADXT_Compression_Types)

Отдельный тест прошёл по уникальным ссылкам на цветовые карты и карты блеска из победивших CASP, включая ссылки внутри вложенных и внешних TXTC. Разобраны 9 225 доступных рецептов. Верхний mip всех 10 436 найденных текстур `_IMG` декодирован в RGBA8. В пакетах VFS отсутствовали 608 ключей `_IMG`, 555 ключей TXTC и один ключ композитора ткани TXTF. Доля 10 436 из 10 436 относится к присутствующим изображениям на этом пути. Композиция материалов здесь не проверялась. [Mod The Sims — поля CASP](https://modthesims.info/wiki.php?title=Sims_3%3A0x034AEECB) · [Типы ресурсов](https://modthesims.info/wiki.php?title=Sims_3%3APackedFileTypes)

## Проверка кандидатов RLE

Публичные списки расходятся по типу `0x2F7D0002`. В таблице Mod The Sims он помечен как UI Image (TGA), а список обработчиков s3pi указывает JPEG. Список Gibbed выделяет TGA под `0x2F7D0006`. [Mod The Sims Wiki — типы ресурсов](https://direct.modthesims.info/wiki.php?title=Sims_3%3APackedFileTypes) · [Список обработчиков s3pi](https://github.com/marcos4503/sims3-package-interface/blob/main/S3PI-Library-DLLs-Source/s3pi%20Wrappers/ImageResource/ImageResources.txt) · [Таблица Gibbed.Sims3](https://github.com/gibbed/Gibbed.Sims3/blob/master/bin/lists/types.xml)

RLE2 (`0x3453CF95`) и RLES (`0xBA856C78`) документированы для The Sims 4. У обоих описанный заголовок начинается с `DXT5`, по смещению 4 расположен четырёхбайтовый тег варианта. В RLE2 предварительно описана таблица смещений потоков каждого mip-уровня. Семантика всех полей RLES и его отличия от RLE2 в этой работе не проверялись. [Структура RLE2](https://db.modthesims.info/wiki.php?title=Sims_4:0x3453CF95) · [Структура RLES](https://direct.modthesims.info/wiki.php?title=Sims_4%3A0xBA856C78)

Проверки из [PR #13](https://github.com/Asofwar/openhood/pull/13) и [PR #22](https://github.com/Asofwar/openhood/pull/22) повторены на Steam-установке 1.67.2.024037. Прочитаны все 1 000 611 записей во всех пакетах, обнаруженных `GameInstall`, включая записи, перекрытые другими пакетами.

| Признак | Найдено |
| --- | ---: |
| Типы `0x3453CF95` и `0xBA856C78` | 0 |
| Теги `RLE2` и `RLES` по смещению 0 или 4 | 0 |
| Типы `0x2F7D0002` и `0x2F7D0006` и футер TGA v2 | 0 |
| TGA типов 9–11 без футера с полным покрытием RLE-пакетами | 0 |
| `0x2F7D0004`, PNG | 16 815 |
| `0x2F7D0004`, заглушки | 3 961 |

Ранние TGA проверялись по заголовку, расположению палитры и полному покрытию изображения пакетами до конца записи. Результат относится к указанным признакам и проверенной установке. Ветвь задачи `03-rle-textures` закрыта по результату проверки отсутствия RLE2/RLES. [Спецификация Truevision TGA](https://raw.githubusercontent.com/DEAKSoftware/Truevision-TGA/master/truevision-tga.pdf)

```powershell
$env:OPENHOOD_GAME_DIR = 'D:\OpenHood\The Sims 3'
rtk proxy cargo test --release --locked -p oh-tools --test installed_textures -- --ignored --nocapture
```

## Источники

- [Microsoft Learn — структура и размещение данных DDS](https://learn.microsoft.com/en-us/windows/win32/direct3ddds/dx-graphics-dds-pguide)
- [Microsoft Learn — форматы BC1, BC2 и BC3](https://learn.microsoft.com/en-us/windows/win32/direct3d10/d3d10-graphics-programming-guide-resources-block-compression)
- [Microsoft Learn — форматы Direct3D 9](https://learn.microsoft.com/en-us/windows/win32/direct3d9/d3dformat)
- [Mod The Sims Wiki — типы ресурсов](https://modthesims.info/wiki.php?title=Sims_3%3APackedFileTypes)
- [Mod The Sims Wiki — таблица типов The Sims 4](https://modthesims.info/wiki.php?title=Sims_4%3APackedFileTypes)
