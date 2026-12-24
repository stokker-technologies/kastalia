from kastalia.model.v1 import property_pb2 as _property_pb2
from google.protobuf.internal import containers as _containers
from google.protobuf.internal import enum_type_wrapper as _enum_type_wrapper
from google.protobuf import descriptor as _descriptor
from google.protobuf import message as _message
from collections.abc import Iterable as _Iterable, Mapping as _Mapping
from typing import ClassVar as _ClassVar, Optional as _Optional, Union as _Union

DESCRIPTOR: _descriptor.FileDescriptor

class QuerySort(int, metaclass=_enum_type_wrapper.EnumTypeWrapper):
    __slots__ = ()
    QUERY_SORT_UNSPECIFIED: _ClassVar[QuerySort]
    QUERY_SORT_LABEL: _ClassVar[QuerySort]
    QUERY_SORT_CREATED_AT: _ClassVar[QuerySort]
    QUERY_SORT_UPDATED_AT: _ClassVar[QuerySort]
    QUERY_SORT_ATTRIBUTE: _ClassVar[QuerySort]

class NodeKind(int, metaclass=_enum_type_wrapper.EnumTypeWrapper):
    __slots__ = ()
    NODE_KIND_UNSPECIFIED: _ClassVar[NodeKind]
    NODE_KIND_PAGE: _ClassVar[NodeKind]
    NODE_KIND_BLOCK: _ClassVar[NodeKind]

class TaskStatus(int, metaclass=_enum_type_wrapper.EnumTypeWrapper):
    __slots__ = ()
    TASK_STATUS_UNSPECIFIED: _ClassVar[TaskStatus]
    TASK_STATUS_TODO: _ClassVar[TaskStatus]
    TASK_STATUS_DOING: _ClassVar[TaskStatus]
    TASK_STATUS_DONE: _ClassVar[TaskStatus]
    TASK_STATUS_CANCELED: _ClassVar[TaskStatus]

class ChangeCause(int, metaclass=_enum_type_wrapper.EnumTypeWrapper):
    __slots__ = ()
    CHANGE_CAUSE_UNSPECIFIED: _ClassVar[ChangeCause]
    CHANGE_CAUSE_EDIT: _ClassVar[ChangeCause]
    CHANGE_CAUSE_UNDO: _ClassVar[ChangeCause]
    CHANGE_CAUSE_REDO: _ClassVar[ChangeCause]

class ExportFormat(int, metaclass=_enum_type_wrapper.EnumTypeWrapper):
    __slots__ = ()
    EXPORT_FORMAT_UNSPECIFIED: _ClassVar[ExportFormat]
    EXPORT_FORMAT_PDF: _ClassVar[ExportFormat]
    EXPORT_FORMAT_PDF_A: _ClassVar[ExportFormat]
    EXPORT_FORMAT_MARKDOWN: _ClassVar[ExportFormat]
    EXPORT_FORMAT_WEBSITE: _ClassVar[ExportFormat]

class OpKind(int, metaclass=_enum_type_wrapper.EnumTypeWrapper):
    __slots__ = ()
    OP_KIND_UNSPECIFIED: _ClassVar[OpKind]
    OP_KIND_CREATE: _ClassVar[OpKind]
    OP_KIND_PLACE: _ClassVar[OpKind]
    OP_KIND_TEXT: _ClassVar[OpKind]
    OP_KIND_TITLE: _ClassVar[OpKind]
    OP_KIND_FOLD: _ClassVar[OpKind]
    OP_KIND_VALUE: _ClassVar[OpKind]
    OP_KIND_DELETE: _ClassVar[OpKind]
    OP_KIND_UNDELETE: _ClassVar[OpKind]
    OP_KIND_FILE: _ClassVar[OpKind]
QUERY_SORT_UNSPECIFIED: QuerySort
QUERY_SORT_LABEL: QuerySort
QUERY_SORT_CREATED_AT: QuerySort
QUERY_SORT_UPDATED_AT: QuerySort
QUERY_SORT_ATTRIBUTE: QuerySort
NODE_KIND_UNSPECIFIED: NodeKind
NODE_KIND_PAGE: NodeKind
NODE_KIND_BLOCK: NodeKind
TASK_STATUS_UNSPECIFIED: TaskStatus
TASK_STATUS_TODO: TaskStatus
TASK_STATUS_DOING: TaskStatus
TASK_STATUS_DONE: TaskStatus
TASK_STATUS_CANCELED: TaskStatus
CHANGE_CAUSE_UNSPECIFIED: ChangeCause
CHANGE_CAUSE_EDIT: ChangeCause
CHANGE_CAUSE_UNDO: ChangeCause
CHANGE_CAUSE_REDO: ChangeCause
EXPORT_FORMAT_UNSPECIFIED: ExportFormat
EXPORT_FORMAT_PDF: ExportFormat
EXPORT_FORMAT_PDF_A: ExportFormat
EXPORT_FORMAT_MARKDOWN: ExportFormat
EXPORT_FORMAT_WEBSITE: ExportFormat
OP_KIND_UNSPECIFIED: OpKind
OP_KIND_CREATE: OpKind
OP_KIND_PLACE: OpKind
OP_KIND_TEXT: OpKind
OP_KIND_TITLE: OpKind
OP_KIND_FOLD: OpKind
OP_KIND_VALUE: OpKind
OP_KIND_DELETE: OpKind
OP_KIND_UNDELETE: OpKind
OP_KIND_FILE: OpKind

class GetGraphRequest(_message.Message):
    __slots__ = ()
    def __init__(self) -> None: ...

class GetGraphResponse(_message.Message):
    __slots__ = ("graph",)
    GRAPH_FIELD_NUMBER: _ClassVar[int]
    graph: GraphInfo
    def __init__(self, graph: _Optional[_Union[GraphInfo, _Mapping]] = ...) -> None: ...

class ListPagesRequest(_message.Message):
    __slots__ = ()
    def __init__(self) -> None: ...

class QueryPagesRequest(_message.Message):
    __slots__ = ("query",)
    QUERY_FIELD_NUMBER: _ClassVar[int]
    query: NodeQuery
    def __init__(self, query: _Optional[_Union[NodeQuery, _Mapping]] = ...) -> None: ...

class QueryPagesResponse(_message.Message):
    __slots__ = ("pages",)
    PAGES_FIELD_NUMBER: _ClassVar[int]
    pages: _containers.RepeatedCompositeFieldContainer[PageInfo]
    def __init__(self, pages: _Optional[_Iterable[_Union[PageInfo, _Mapping]]] = ...) -> None: ...

class RunQueryRequest(_message.Message):
    __slots__ = ("text", "today", "limit")
    TEXT_FIELD_NUMBER: _ClassVar[int]
    TODAY_FIELD_NUMBER: _ClassVar[int]
    LIMIT_FIELD_NUMBER: _ClassVar[int]
    text: str
    today: _property_pb2.Date
    limit: int
    def __init__(self, text: _Optional[str] = ..., today: _Optional[_Union[_property_pb2.Date, _Mapping]] = ..., limit: _Optional[int] = ...) -> None: ...

class RunQueryResponse(_message.Message):
    __slots__ = ("columns", "rows", "more")
    COLUMNS_FIELD_NUMBER: _ClassVar[int]
    ROWS_FIELD_NUMBER: _ClassVar[int]
    MORE_FIELD_NUMBER: _ClassVar[int]
    columns: _containers.RepeatedCompositeFieldContainer[QueryColumn]
    rows: _containers.RepeatedCompositeFieldContainer[QueryRow]
    more: bool
    def __init__(self, columns: _Optional[_Iterable[_Union[QueryColumn, _Mapping]]] = ..., rows: _Optional[_Iterable[_Union[QueryRow, _Mapping]]] = ..., more: _Optional[bool] = ...) -> None: ...

class QueryColumn(_message.Message):
    __slots__ = ("field", "label")
    FIELD_FIELD_NUMBER: _ClassVar[int]
    LABEL_FIELD_NUMBER: _ClassVar[int]
    field: str
    label: str
    def __init__(self, field: _Optional[str] = ..., label: _Optional[str] = ...) -> None: ...

class QueryRow(_message.Message):
    __slots__ = ("id", "kind", "page", "group", "cells")
    ID_FIELD_NUMBER: _ClassVar[int]
    KIND_FIELD_NUMBER: _ClassVar[int]
    PAGE_FIELD_NUMBER: _ClassVar[int]
    GROUP_FIELD_NUMBER: _ClassVar[int]
    CELLS_FIELD_NUMBER: _ClassVar[int]
    id: str
    kind: NodeKind
    page: str
    group: str
    cells: _containers.RepeatedCompositeFieldContainer[QueryCell]
    def __init__(self, id: _Optional[str] = ..., kind: _Optional[_Union[NodeKind, str]] = ..., page: _Optional[str] = ..., group: _Optional[str] = ..., cells: _Optional[_Iterable[_Union[QueryCell, _Mapping]]] = ...) -> None: ...

class QueryCell(_message.Message):
    __slots__ = ("text",)
    TEXT_FIELD_NUMBER: _ClassVar[int]
    text: str
    def __init__(self, text: _Optional[str] = ...) -> None: ...

class QueryBlocksRequest(_message.Message):
    __slots__ = ("query",)
    QUERY_FIELD_NUMBER: _ClassVar[int]
    query: NodeQuery
    def __init__(self, query: _Optional[_Union[NodeQuery, _Mapping]] = ...) -> None: ...

class QueryBlocksResponse(_message.Message):
    __slots__ = ("blocks",)
    BLOCKS_FIELD_NUMBER: _ClassVar[int]
    blocks: _containers.RepeatedCompositeFieldContainer[BlockInfo]
    def __init__(self, blocks: _Optional[_Iterable[_Union[BlockInfo, _Mapping]]] = ...) -> None: ...

class ListPagesResponse(_message.Message):
    __slots__ = ("pages",)
    PAGES_FIELD_NUMBER: _ClassVar[int]
    pages: _containers.RepeatedCompositeFieldContainer[PageInfo]
    def __init__(self, pages: _Optional[_Iterable[_Union[PageInfo, _Mapping]]] = ...) -> None: ...

class GetPageRequest(_message.Message):
    __slots__ = ("title", "id", "identifier", "journal")
    TITLE_FIELD_NUMBER: _ClassVar[int]
    ID_FIELD_NUMBER: _ClassVar[int]
    IDENTIFIER_FIELD_NUMBER: _ClassVar[int]
    JOURNAL_FIELD_NUMBER: _ClassVar[int]
    title: str
    id: str
    identifier: str
    journal: _property_pb2.Date
    def __init__(self, title: _Optional[str] = ..., id: _Optional[str] = ..., identifier: _Optional[str] = ..., journal: _Optional[_Union[_property_pb2.Date, _Mapping]] = ...) -> None: ...

class GetPageResponse(_message.Message):
    __slots__ = ("page",)
    PAGE_FIELD_NUMBER: _ClassVar[int]
    page: PageInfo
    def __init__(self, page: _Optional[_Union[PageInfo, _Mapping]] = ...) -> None: ...

class GetTreeRequest(_message.Message):
    __slots__ = ("page",)
    PAGE_FIELD_NUMBER: _ClassVar[int]
    page: str
    def __init__(self, page: _Optional[str] = ...) -> None: ...

class GetTreeResponse(_message.Message):
    __slots__ = ("page",)
    PAGE_FIELD_NUMBER: _ClassVar[int]
    page: Page
    def __init__(self, page: _Optional[_Union[Page, _Mapping]] = ...) -> None: ...

class ListJournalsRequest(_message.Message):
    __slots__ = ()
    def __init__(self) -> None: ...

class ListJournalsResponse(_message.Message):
    __slots__ = ("pages",)
    PAGES_FIELD_NUMBER: _ClassVar[int]
    pages: _containers.RepeatedCompositeFieldContainer[PageInfo]
    def __init__(self, pages: _Optional[_Iterable[_Union[PageInfo, _Mapping]]] = ...) -> None: ...

class ListFavoritesRequest(_message.Message):
    __slots__ = ()
    def __init__(self) -> None: ...

class ListFavoritesResponse(_message.Message):
    __slots__ = ("pages",)
    PAGES_FIELD_NUMBER: _ClassVar[int]
    pages: _containers.RepeatedCompositeFieldContainer[PageInfo]
    def __init__(self, pages: _Optional[_Iterable[_Union[PageInfo, _Mapping]]] = ...) -> None: ...

class GetBlockRequest(_message.Message):
    __slots__ = ("block",)
    BLOCK_FIELD_NUMBER: _ClassVar[int]
    block: str
    def __init__(self, block: _Optional[str] = ...) -> None: ...

class GetBlockResponse(_message.Message):
    __slots__ = ("block",)
    BLOCK_FIELD_NUMBER: _ClassVar[int]
    block: BlockInfo
    def __init__(self, block: _Optional[_Union[BlockInfo, _Mapping]] = ...) -> None: ...

class ListChildrenRequest(_message.Message):
    __slots__ = ("parent",)
    PARENT_FIELD_NUMBER: _ClassVar[int]
    parent: str
    def __init__(self, parent: _Optional[str] = ...) -> None: ...

class ListChildrenResponse(_message.Message):
    __slots__ = ("blocks",)
    BLOCKS_FIELD_NUMBER: _ClassVar[int]
    blocks: _containers.RepeatedCompositeFieldContainer[BlockInfo]
    def __init__(self, blocks: _Optional[_Iterable[_Union[BlockInfo, _Mapping]]] = ...) -> None: ...

class SearchRequest(_message.Message):
    __slots__ = ("query", "limit")
    QUERY_FIELD_NUMBER: _ClassVar[int]
    LIMIT_FIELD_NUMBER: _ClassVar[int]
    query: str
    limit: int
    def __init__(self, query: _Optional[str] = ..., limit: _Optional[int] = ...) -> None: ...

class SearchResponse(_message.Message):
    __slots__ = ("hits",)
    HITS_FIELD_NUMBER: _ClassVar[int]
    hits: _containers.RepeatedCompositeFieldContainer[Hit]
    def __init__(self, hits: _Optional[_Iterable[_Union[Hit, _Mapping]]] = ...) -> None: ...

class ListTagsRequest(_message.Message):
    __slots__ = ()
    def __init__(self) -> None: ...

class ListTagsResponse(_message.Message):
    __slots__ = ("tags",)
    TAGS_FIELD_NUMBER: _ClassVar[int]
    tags: _containers.RepeatedCompositeFieldContainer[Tag]
    def __init__(self, tags: _Optional[_Iterable[_Union[Tag, _Mapping]]] = ...) -> None: ...

class ListTaggedRequest(_message.Message):
    __slots__ = ("tag",)
    TAG_FIELD_NUMBER: _ClassVar[int]
    tag: str
    def __init__(self, tag: _Optional[str] = ...) -> None: ...

class ListTaggedResponse(_message.Message):
    __slots__ = ("blocks", "pages")
    BLOCKS_FIELD_NUMBER: _ClassVar[int]
    PAGES_FIELD_NUMBER: _ClassVar[int]
    blocks: _containers.RepeatedCompositeFieldContainer[BlockInfo]
    pages: _containers.RepeatedCompositeFieldContainer[PageInfo]
    def __init__(self, blocks: _Optional[_Iterable[_Union[BlockInfo, _Mapping]]] = ..., pages: _Optional[_Iterable[_Union[PageInfo, _Mapping]]] = ...) -> None: ...

class ListTasksRequest(_message.Message):
    __slots__ = ("statuses", "states")
    STATUSES_FIELD_NUMBER: _ClassVar[int]
    STATES_FIELD_NUMBER: _ClassVar[int]
    statuses: _containers.RepeatedScalarFieldContainer[TaskStatus]
    states: _containers.RepeatedScalarFieldContainer[str]
    def __init__(self, statuses: _Optional[_Iterable[_Union[TaskStatus, str]]] = ..., states: _Optional[_Iterable[str]] = ...) -> None: ...

class ListTasksResponse(_message.Message):
    __slots__ = ("blocks",)
    BLOCKS_FIELD_NUMBER: _ClassVar[int]
    blocks: _containers.RepeatedCompositeFieldContainer[BlockInfo]
    def __init__(self, blocks: _Optional[_Iterable[_Union[BlockInfo, _Mapping]]] = ...) -> None: ...

class ListBacklinksRequest(_message.Message):
    __slots__ = ("page",)
    PAGE_FIELD_NUMBER: _ClassVar[int]
    page: str
    def __init__(self, page: _Optional[str] = ...) -> None: ...

class ListBacklinksResponse(_message.Message):
    __slots__ = ("groups",)
    GROUPS_FIELD_NUMBER: _ClassVar[int]
    groups: _containers.RepeatedCompositeFieldContainer[Backlinks]
    def __init__(self, groups: _Optional[_Iterable[_Union[Backlinks, _Mapping]]] = ...) -> None: ...

class ListBlockReferencesRequest(_message.Message):
    __slots__ = ("block",)
    BLOCK_FIELD_NUMBER: _ClassVar[int]
    block: str
    def __init__(self, block: _Optional[str] = ...) -> None: ...

class ListBlockReferencesResponse(_message.Message):
    __slots__ = ("groups",)
    GROUPS_FIELD_NUMBER: _ClassVar[int]
    groups: _containers.RepeatedCompositeFieldContainer[Backlinks]
    def __init__(self, groups: _Optional[_Iterable[_Union[Backlinks, _Mapping]]] = ...) -> None: ...

class ListUnlinkedReferencesRequest(_message.Message):
    __slots__ = ("page",)
    PAGE_FIELD_NUMBER: _ClassVar[int]
    page: str
    def __init__(self, page: _Optional[str] = ...) -> None: ...

class ListUnlinkedReferencesResponse(_message.Message):
    __slots__ = ("groups",)
    GROUPS_FIELD_NUMBER: _ClassVar[int]
    groups: _containers.RepeatedCompositeFieldContainer[Backlinks]
    def __init__(self, groups: _Optional[_Iterable[_Union[Backlinks, _Mapping]]] = ...) -> None: ...

class ListReferencesRequest(_message.Message):
    __slots__ = ("block",)
    BLOCK_FIELD_NUMBER: _ClassVar[int]
    block: str
    def __init__(self, block: _Optional[str] = ...) -> None: ...

class ListReferencesResponse(_message.Message):
    __slots__ = ("titles",)
    TITLES_FIELD_NUMBER: _ClassVar[int]
    titles: _containers.RepeatedScalarFieldContainer[str]
    def __init__(self, titles: _Optional[_Iterable[str]] = ...) -> None: ...

class ReadFileRequest(_message.Message):
    __slots__ = ("hash",)
    HASH_FIELD_NUMBER: _ClassVar[int]
    hash: str
    def __init__(self, hash: _Optional[str] = ...) -> None: ...

class ReadFileResponse(_message.Message):
    __slots__ = ("data",)
    DATA_FIELD_NUMBER: _ClassVar[int]
    data: bytes
    def __init__(self, data: _Optional[bytes] = ...) -> None: ...

class ExportPagesRequest(_message.Message):
    __slots__ = ("pages", "child_pages", "format", "title")
    PAGES_FIELD_NUMBER: _ClassVar[int]
    CHILD_PAGES_FIELD_NUMBER: _ClassVar[int]
    FORMAT_FIELD_NUMBER: _ClassVar[int]
    TITLE_FIELD_NUMBER: _ClassVar[int]
    pages: _containers.RepeatedScalarFieldContainer[str]
    child_pages: bool
    format: ExportFormat
    title: str
    def __init__(self, pages: _Optional[_Iterable[str]] = ..., child_pages: _Optional[bool] = ..., format: _Optional[_Union[ExportFormat, str]] = ..., title: _Optional[str] = ...) -> None: ...

class ExportPagesResponse(_message.Message):
    __slots__ = ("summary", "file", "data")
    SUMMARY_FIELD_NUMBER: _ClassVar[int]
    FILE_FIELD_NUMBER: _ClassVar[int]
    DATA_FIELD_NUMBER: _ClassVar[int]
    summary: ExportSummary
    file: str
    data: bytes
    def __init__(self, summary: _Optional[_Union[ExportSummary, _Mapping]] = ..., file: _Optional[str] = ..., data: _Optional[bytes] = ...) -> None: ...

class ExportSummary(_message.Message):
    __slots__ = ("folder", "title", "pages", "problems")
    FOLDER_FIELD_NUMBER: _ClassVar[int]
    TITLE_FIELD_NUMBER: _ClassVar[int]
    PAGES_FIELD_NUMBER: _ClassVar[int]
    PROBLEMS_FIELD_NUMBER: _ClassVar[int]
    folder: bool
    title: str
    pages: int
    problems: _containers.RepeatedScalarFieldContainer[str]
    def __init__(self, folder: _Optional[bool] = ..., title: _Optional[str] = ..., pages: _Optional[int] = ..., problems: _Optional[_Iterable[str]] = ...) -> None: ...

class ListChangesRequest(_message.Message):
    __slots__ = ("after",)
    AFTER_FIELD_NUMBER: _ClassVar[int]
    after: int
    def __init__(self, after: _Optional[int] = ...) -> None: ...

class ListChangesResponse(_message.Message):
    __slots__ = ("changes",)
    CHANGES_FIELD_NUMBER: _ClassVar[int]
    changes: _containers.RepeatedCompositeFieldContainer[Change]
    def __init__(self, changes: _Optional[_Iterable[_Union[Change, _Mapping]]] = ...) -> None: ...

class WatchChangesRequest(_message.Message):
    __slots__ = ("after",)
    AFTER_FIELD_NUMBER: _ClassVar[int]
    after: int
    def __init__(self, after: _Optional[int] = ...) -> None: ...

class WatchChangesResponse(_message.Message):
    __slots__ = ("changes",)
    CHANGES_FIELD_NUMBER: _ClassVar[int]
    changes: _containers.RepeatedCompositeFieldContainer[Change]
    def __init__(self, changes: _Optional[_Iterable[_Union[Change, _Mapping]]] = ...) -> None: ...

class CreatePageRequest(_message.Message):
    __slots__ = ("title", "blocks")
    TITLE_FIELD_NUMBER: _ClassVar[int]
    BLOCKS_FIELD_NUMBER: _ClassVar[int]
    title: str
    blocks: _containers.RepeatedCompositeFieldContainer[OutlineBlock]
    def __init__(self, title: _Optional[str] = ..., blocks: _Optional[_Iterable[_Union[OutlineBlock, _Mapping]]] = ...) -> None: ...

class CreatePageResponse(_message.Message):
    __slots__ = ("page",)
    PAGE_FIELD_NUMBER: _ClassVar[int]
    page: str
    def __init__(self, page: _Optional[str] = ...) -> None: ...

class EnsurePageRequest(_message.Message):
    __slots__ = ("title",)
    TITLE_FIELD_NUMBER: _ClassVar[int]
    title: str
    def __init__(self, title: _Optional[str] = ...) -> None: ...

class EnsurePageResponse(_message.Message):
    __slots__ = ("page",)
    PAGE_FIELD_NUMBER: _ClassVar[int]
    page: str
    def __init__(self, page: _Optional[str] = ...) -> None: ...

class RenamePageRequest(_message.Message):
    __slots__ = ("page", "title")
    PAGE_FIELD_NUMBER: _ClassVar[int]
    TITLE_FIELD_NUMBER: _ClassVar[int]
    page: str
    title: str
    def __init__(self, page: _Optional[str] = ..., title: _Optional[str] = ...) -> None: ...

class RenamePageResponse(_message.Message):
    __slots__ = ()
    def __init__(self) -> None: ...

class DeletePageRequest(_message.Message):
    __slots__ = ("page",)
    PAGE_FIELD_NUMBER: _ClassVar[int]
    page: str
    def __init__(self, page: _Optional[str] = ...) -> None: ...

class DeletePageResponse(_message.Message):
    __slots__ = ()
    def __init__(self) -> None: ...

class EnsureJournalRequest(_message.Message):
    __slots__ = ("date",)
    DATE_FIELD_NUMBER: _ClassVar[int]
    date: _property_pb2.Date
    def __init__(self, date: _Optional[_Union[_property_pb2.Date, _Mapping]] = ...) -> None: ...

class EnsureJournalResponse(_message.Message):
    __slots__ = ("page",)
    PAGE_FIELD_NUMBER: _ClassVar[int]
    page: str
    def __init__(self, page: _Optional[str] = ...) -> None: ...

class AppendOutlineRequest(_message.Message):
    __slots__ = ("page", "blocks")
    PAGE_FIELD_NUMBER: _ClassVar[int]
    BLOCKS_FIELD_NUMBER: _ClassVar[int]
    page: str
    blocks: _containers.RepeatedCompositeFieldContainer[OutlineBlock]
    def __init__(self, page: _Optional[str] = ..., blocks: _Optional[_Iterable[_Union[OutlineBlock, _Mapping]]] = ...) -> None: ...

class AppendOutlineResponse(_message.Message):
    __slots__ = ("blocks",)
    BLOCKS_FIELD_NUMBER: _ClassVar[int]
    blocks: _containers.RepeatedScalarFieldContainer[str]
    def __init__(self, blocks: _Optional[_Iterable[str]] = ...) -> None: ...

class InsertOutlineRequest(_message.Message):
    __slots__ = ("parent", "position", "blocks")
    PARENT_FIELD_NUMBER: _ClassVar[int]
    POSITION_FIELD_NUMBER: _ClassVar[int]
    BLOCKS_FIELD_NUMBER: _ClassVar[int]
    parent: str
    position: Position
    blocks: _containers.RepeatedCompositeFieldContainer[OutlineBlock]
    def __init__(self, parent: _Optional[str] = ..., position: _Optional[_Union[Position, _Mapping]] = ..., blocks: _Optional[_Iterable[_Union[OutlineBlock, _Mapping]]] = ...) -> None: ...

class InsertOutlineResponse(_message.Message):
    __slots__ = ("blocks",)
    BLOCKS_FIELD_NUMBER: _ClassVar[int]
    blocks: _containers.RepeatedScalarFieldContainer[str]
    def __init__(self, blocks: _Optional[_Iterable[str]] = ...) -> None: ...

class InsertBlockRequest(_message.Message):
    __slots__ = ("parent", "position", "content")
    PARENT_FIELD_NUMBER: _ClassVar[int]
    POSITION_FIELD_NUMBER: _ClassVar[int]
    CONTENT_FIELD_NUMBER: _ClassVar[int]
    parent: str
    position: Position
    content: str
    def __init__(self, parent: _Optional[str] = ..., position: _Optional[_Union[Position, _Mapping]] = ..., content: _Optional[str] = ...) -> None: ...

class InsertBlockResponse(_message.Message):
    __slots__ = ("block",)
    BLOCK_FIELD_NUMBER: _ClassVar[int]
    block: str
    def __init__(self, block: _Optional[str] = ...) -> None: ...

class SetContentRequest(_message.Message):
    __slots__ = ("block", "content", "collapsed")
    BLOCK_FIELD_NUMBER: _ClassVar[int]
    CONTENT_FIELD_NUMBER: _ClassVar[int]
    COLLAPSED_FIELD_NUMBER: _ClassVar[int]
    block: str
    content: str
    collapsed: bool
    def __init__(self, block: _Optional[str] = ..., content: _Optional[str] = ..., collapsed: _Optional[bool] = ...) -> None: ...

class SetContentResponse(_message.Message):
    __slots__ = ()
    def __init__(self) -> None: ...

class MoveBlockRequest(_message.Message):
    __slots__ = ("block", "parent", "position")
    BLOCK_FIELD_NUMBER: _ClassVar[int]
    PARENT_FIELD_NUMBER: _ClassVar[int]
    POSITION_FIELD_NUMBER: _ClassVar[int]
    block: str
    parent: str
    position: Position
    def __init__(self, block: _Optional[str] = ..., parent: _Optional[str] = ..., position: _Optional[_Union[Position, _Mapping]] = ...) -> None: ...

class MoveBlockResponse(_message.Message):
    __slots__ = ()
    def __init__(self) -> None: ...

class DeleteBlockRequest(_message.Message):
    __slots__ = ("block",)
    BLOCK_FIELD_NUMBER: _ClassVar[int]
    block: str
    def __init__(self, block: _Optional[str] = ...) -> None: ...

class DeleteBlockResponse(_message.Message):
    __slots__ = ()
    def __init__(self) -> None: ...

class SetCollapsedRequest(_message.Message):
    __slots__ = ("block", "collapsed")
    BLOCK_FIELD_NUMBER: _ClassVar[int]
    COLLAPSED_FIELD_NUMBER: _ClassVar[int]
    block: str
    collapsed: bool
    def __init__(self, block: _Optional[str] = ..., collapsed: _Optional[bool] = ...) -> None: ...

class SetCollapsedResponse(_message.Message):
    __slots__ = ()
    def __init__(self) -> None: ...

class SetTaskStatusRequest(_message.Message):
    __slots__ = ("block", "status", "state")
    BLOCK_FIELD_NUMBER: _ClassVar[int]
    STATUS_FIELD_NUMBER: _ClassVar[int]
    STATE_FIELD_NUMBER: _ClassVar[int]
    block: str
    status: TaskStatus
    state: str
    def __init__(self, block: _Optional[str] = ..., status: _Optional[_Union[TaskStatus, str]] = ..., state: _Optional[str] = ...) -> None: ...

class SetTaskStatusResponse(_message.Message):
    __slots__ = ()
    def __init__(self) -> None: ...

class SetPropertyRequest(_message.Message):
    __slots__ = ("node", "key", "value")
    NODE_FIELD_NUMBER: _ClassVar[int]
    KEY_FIELD_NUMBER: _ClassVar[int]
    VALUE_FIELD_NUMBER: _ClassVar[int]
    node: str
    key: str
    value: _property_pb2.PropertyValue
    def __init__(self, node: _Optional[str] = ..., key: _Optional[str] = ..., value: _Optional[_Union[_property_pb2.PropertyValue, _Mapping]] = ...) -> None: ...

class SetPropertyResponse(_message.Message):
    __slots__ = ()
    def __init__(self) -> None: ...

class SetFavoriteRequest(_message.Message):
    __slots__ = ("page", "favorite")
    PAGE_FIELD_NUMBER: _ClassVar[int]
    FAVORITE_FIELD_NUMBER: _ClassVar[int]
    page: str
    favorite: bool
    def __init__(self, page: _Optional[str] = ..., favorite: _Optional[bool] = ...) -> None: ...

class SetFavoriteResponse(_message.Message):
    __slots__ = ()
    def __init__(self) -> None: ...

class SetDescriptionRequest(_message.Message):
    __slots__ = ("page", "description")
    PAGE_FIELD_NUMBER: _ClassVar[int]
    DESCRIPTION_FIELD_NUMBER: _ClassVar[int]
    page: str
    description: str
    def __init__(self, page: _Optional[str] = ..., description: _Optional[str] = ...) -> None: ...

class SetDescriptionResponse(_message.Message):
    __slots__ = ()
    def __init__(self) -> None: ...

class SetTagsRequest(_message.Message):
    __slots__ = ("node", "tags")
    NODE_FIELD_NUMBER: _ClassVar[int]
    TAGS_FIELD_NUMBER: _ClassVar[int]
    node: str
    tags: _containers.RepeatedScalarFieldContainer[str]
    def __init__(self, node: _Optional[str] = ..., tags: _Optional[_Iterable[str]] = ...) -> None: ...

class SetTagsResponse(_message.Message):
    __slots__ = ()
    def __init__(self) -> None: ...

class AttachFileRequest(_message.Message):
    __slots__ = ("node", "name", "data")
    NODE_FIELD_NUMBER: _ClassVar[int]
    NAME_FIELD_NUMBER: _ClassVar[int]
    DATA_FIELD_NUMBER: _ClassVar[int]
    node: str
    name: str
    data: bytes
    def __init__(self, node: _Optional[str] = ..., name: _Optional[str] = ..., data: _Optional[bytes] = ...) -> None: ...

class AttachFileResponse(_message.Message):
    __slots__ = ("file",)
    FILE_FIELD_NUMBER: _ClassVar[int]
    file: File
    def __init__(self, file: _Optional[_Union[File, _Mapping]] = ...) -> None: ...

class DetachFileRequest(_message.Message):
    __slots__ = ("node", "file")
    NODE_FIELD_NUMBER: _ClassVar[int]
    FILE_FIELD_NUMBER: _ClassVar[int]
    node: str
    file: str
    def __init__(self, node: _Optional[str] = ..., file: _Optional[str] = ...) -> None: ...

class DetachFileResponse(_message.Message):
    __slots__ = ()
    def __init__(self) -> None: ...

class UndoRequest(_message.Message):
    __slots__ = ()
    def __init__(self) -> None: ...

class UndoResponse(_message.Message):
    __slots__ = ("undone",)
    UNDONE_FIELD_NUMBER: _ClassVar[int]
    undone: bool
    def __init__(self, undone: _Optional[bool] = ...) -> None: ...

class RedoRequest(_message.Message):
    __slots__ = ()
    def __init__(self) -> None: ...

class RedoResponse(_message.Message):
    __slots__ = ("redone",)
    REDONE_FIELD_NUMBER: _ClassVar[int]
    redone: bool
    def __init__(self, redone: _Optional[bool] = ...) -> None: ...

class GraphInfo(_message.Message):
    __slots__ = ("id", "path", "read_only", "principal", "last_change")
    ID_FIELD_NUMBER: _ClassVar[int]
    PATH_FIELD_NUMBER: _ClassVar[int]
    READ_ONLY_FIELD_NUMBER: _ClassVar[int]
    PRINCIPAL_FIELD_NUMBER: _ClassVar[int]
    LAST_CHANGE_FIELD_NUMBER: _ClassVar[int]
    id: str
    path: str
    read_only: bool
    principal: str
    last_change: int
    def __init__(self, id: _Optional[str] = ..., path: _Optional[str] = ..., read_only: _Optional[bool] = ..., principal: _Optional[str] = ..., last_change: _Optional[int] = ...) -> None: ...

class PageInfo(_message.Message):
    __slots__ = ("id", "title", "journal", "properties", "block_count", "metadata")
    class PropertiesEntry(_message.Message):
        __slots__ = ("key", "value")
        KEY_FIELD_NUMBER: _ClassVar[int]
        VALUE_FIELD_NUMBER: _ClassVar[int]
        key: str
        value: _property_pb2.PropertyValue
        def __init__(self, key: _Optional[str] = ..., value: _Optional[_Union[_property_pb2.PropertyValue, _Mapping]] = ...) -> None: ...
    ID_FIELD_NUMBER: _ClassVar[int]
    TITLE_FIELD_NUMBER: _ClassVar[int]
    JOURNAL_FIELD_NUMBER: _ClassVar[int]
    PROPERTIES_FIELD_NUMBER: _ClassVar[int]
    BLOCK_COUNT_FIELD_NUMBER: _ClassVar[int]
    METADATA_FIELD_NUMBER: _ClassVar[int]
    id: str
    title: str
    journal: _property_pb2.Date
    properties: _containers.MessageMap[str, _property_pb2.PropertyValue]
    block_count: int
    metadata: Metadata
    def __init__(self, id: _Optional[str] = ..., title: _Optional[str] = ..., journal: _Optional[_Union[_property_pb2.Date, _Mapping]] = ..., properties: _Optional[_Mapping[str, _property_pb2.PropertyValue]] = ..., block_count: _Optional[int] = ..., metadata: _Optional[_Union[Metadata, _Mapping]] = ...) -> None: ...

class Metadata(_message.Message):
    __slots__ = ("identifier", "label", "description", "tags", "attributes", "created_at_ms", "updated_at_ms")
    class AttributesEntry(_message.Message):
        __slots__ = ("key", "value")
        KEY_FIELD_NUMBER: _ClassVar[int]
        VALUE_FIELD_NUMBER: _ClassVar[int]
        key: str
        value: _property_pb2.PropertyValue
        def __init__(self, key: _Optional[str] = ..., value: _Optional[_Union[_property_pb2.PropertyValue, _Mapping]] = ...) -> None: ...
    IDENTIFIER_FIELD_NUMBER: _ClassVar[int]
    LABEL_FIELD_NUMBER: _ClassVar[int]
    DESCRIPTION_FIELD_NUMBER: _ClassVar[int]
    TAGS_FIELD_NUMBER: _ClassVar[int]
    ATTRIBUTES_FIELD_NUMBER: _ClassVar[int]
    CREATED_AT_MS_FIELD_NUMBER: _ClassVar[int]
    UPDATED_AT_MS_FIELD_NUMBER: _ClassVar[int]
    identifier: str
    label: str
    description: str
    tags: _containers.RepeatedScalarFieldContainer[str]
    attributes: _containers.MessageMap[str, _property_pb2.PropertyValue]
    created_at_ms: int
    updated_at_ms: int
    def __init__(self, identifier: _Optional[str] = ..., label: _Optional[str] = ..., description: _Optional[str] = ..., tags: _Optional[_Iterable[str]] = ..., attributes: _Optional[_Mapping[str, _property_pb2.PropertyValue]] = ..., created_at_ms: _Optional[int] = ..., updated_at_ms: _Optional[int] = ...) -> None: ...

class NodeQuery(_message.Message):
    __slots__ = ("tags", "attributes", "created_after_ms", "created_before_ms", "updated_after_ms", "updated_before_ms", "sort", "sort_attribute", "descending", "limit")
    TAGS_FIELD_NUMBER: _ClassVar[int]
    ATTRIBUTES_FIELD_NUMBER: _ClassVar[int]
    CREATED_AFTER_MS_FIELD_NUMBER: _ClassVar[int]
    CREATED_BEFORE_MS_FIELD_NUMBER: _ClassVar[int]
    UPDATED_AFTER_MS_FIELD_NUMBER: _ClassVar[int]
    UPDATED_BEFORE_MS_FIELD_NUMBER: _ClassVar[int]
    SORT_FIELD_NUMBER: _ClassVar[int]
    SORT_ATTRIBUTE_FIELD_NUMBER: _ClassVar[int]
    DESCENDING_FIELD_NUMBER: _ClassVar[int]
    LIMIT_FIELD_NUMBER: _ClassVar[int]
    tags: _containers.RepeatedScalarFieldContainer[str]
    attributes: _containers.RepeatedCompositeFieldContainer[AttributeCondition]
    created_after_ms: int
    created_before_ms: int
    updated_after_ms: int
    updated_before_ms: int
    sort: QuerySort
    sort_attribute: str
    descending: bool
    limit: int
    def __init__(self, tags: _Optional[_Iterable[str]] = ..., attributes: _Optional[_Iterable[_Union[AttributeCondition, _Mapping]]] = ..., created_after_ms: _Optional[int] = ..., created_before_ms: _Optional[int] = ..., updated_after_ms: _Optional[int] = ..., updated_before_ms: _Optional[int] = ..., sort: _Optional[_Union[QuerySort, str]] = ..., sort_attribute: _Optional[str] = ..., descending: _Optional[bool] = ..., limit: _Optional[int] = ...) -> None: ...

class AttributeCondition(_message.Message):
    __slots__ = ("key", "value")
    KEY_FIELD_NUMBER: _ClassVar[int]
    VALUE_FIELD_NUMBER: _ClassVar[int]
    key: str
    value: str
    def __init__(self, key: _Optional[str] = ..., value: _Optional[str] = ...) -> None: ...

class Page(_message.Message):
    __slots__ = ("info", "blocks")
    INFO_FIELD_NUMBER: _ClassVar[int]
    BLOCKS_FIELD_NUMBER: _ClassVar[int]
    info: PageInfo
    blocks: _containers.RepeatedCompositeFieldContainer[Block]
    def __init__(self, info: _Optional[_Union[PageInfo, _Mapping]] = ..., blocks: _Optional[_Iterable[_Union[Block, _Mapping]]] = ...) -> None: ...

class Block(_message.Message):
    __slots__ = ("id", "content", "collapsed", "properties", "files", "children", "metadata")
    class PropertiesEntry(_message.Message):
        __slots__ = ("key", "value")
        KEY_FIELD_NUMBER: _ClassVar[int]
        VALUE_FIELD_NUMBER: _ClassVar[int]
        key: str
        value: _property_pb2.PropertyValue
        def __init__(self, key: _Optional[str] = ..., value: _Optional[_Union[_property_pb2.PropertyValue, _Mapping]] = ...) -> None: ...
    ID_FIELD_NUMBER: _ClassVar[int]
    CONTENT_FIELD_NUMBER: _ClassVar[int]
    COLLAPSED_FIELD_NUMBER: _ClassVar[int]
    PROPERTIES_FIELD_NUMBER: _ClassVar[int]
    FILES_FIELD_NUMBER: _ClassVar[int]
    CHILDREN_FIELD_NUMBER: _ClassVar[int]
    METADATA_FIELD_NUMBER: _ClassVar[int]
    id: str
    content: str
    collapsed: bool
    properties: _containers.MessageMap[str, _property_pb2.PropertyValue]
    files: _containers.RepeatedCompositeFieldContainer[File]
    children: _containers.RepeatedCompositeFieldContainer[Block]
    metadata: Metadata
    def __init__(self, id: _Optional[str] = ..., content: _Optional[str] = ..., collapsed: _Optional[bool] = ..., properties: _Optional[_Mapping[str, _property_pb2.PropertyValue]] = ..., files: _Optional[_Iterable[_Union[File, _Mapping]]] = ..., children: _Optional[_Iterable[_Union[Block, _Mapping]]] = ..., metadata: _Optional[_Union[Metadata, _Mapping]] = ...) -> None: ...

class BlockInfo(_message.Message):
    __slots__ = ("id", "content", "page", "parent", "index", "collapsed", "properties", "files", "child_count", "metadata")
    class PropertiesEntry(_message.Message):
        __slots__ = ("key", "value")
        KEY_FIELD_NUMBER: _ClassVar[int]
        VALUE_FIELD_NUMBER: _ClassVar[int]
        key: str
        value: _property_pb2.PropertyValue
        def __init__(self, key: _Optional[str] = ..., value: _Optional[_Union[_property_pb2.PropertyValue, _Mapping]] = ...) -> None: ...
    ID_FIELD_NUMBER: _ClassVar[int]
    CONTENT_FIELD_NUMBER: _ClassVar[int]
    PAGE_FIELD_NUMBER: _ClassVar[int]
    PARENT_FIELD_NUMBER: _ClassVar[int]
    INDEX_FIELD_NUMBER: _ClassVar[int]
    COLLAPSED_FIELD_NUMBER: _ClassVar[int]
    PROPERTIES_FIELD_NUMBER: _ClassVar[int]
    FILES_FIELD_NUMBER: _ClassVar[int]
    CHILD_COUNT_FIELD_NUMBER: _ClassVar[int]
    METADATA_FIELD_NUMBER: _ClassVar[int]
    id: str
    content: str
    page: str
    parent: str
    index: int
    collapsed: bool
    properties: _containers.MessageMap[str, _property_pb2.PropertyValue]
    files: _containers.RepeatedCompositeFieldContainer[File]
    child_count: int
    metadata: Metadata
    def __init__(self, id: _Optional[str] = ..., content: _Optional[str] = ..., page: _Optional[str] = ..., parent: _Optional[str] = ..., index: _Optional[int] = ..., collapsed: _Optional[bool] = ..., properties: _Optional[_Mapping[str, _property_pb2.PropertyValue]] = ..., files: _Optional[_Iterable[_Union[File, _Mapping]]] = ..., child_count: _Optional[int] = ..., metadata: _Optional[_Union[Metadata, _Mapping]] = ...) -> None: ...

class File(_message.Message):
    __slots__ = ("id", "hash", "name", "mime", "size")
    ID_FIELD_NUMBER: _ClassVar[int]
    HASH_FIELD_NUMBER: _ClassVar[int]
    NAME_FIELD_NUMBER: _ClassVar[int]
    MIME_FIELD_NUMBER: _ClassVar[int]
    SIZE_FIELD_NUMBER: _ClassVar[int]
    id: str
    hash: str
    name: str
    mime: str
    size: int
    def __init__(self, id: _Optional[str] = ..., hash: _Optional[str] = ..., name: _Optional[str] = ..., mime: _Optional[str] = ..., size: _Optional[int] = ...) -> None: ...

class Backlinks(_message.Message):
    __slots__ = ("page", "title", "blocks")
    PAGE_FIELD_NUMBER: _ClassVar[int]
    TITLE_FIELD_NUMBER: _ClassVar[int]
    BLOCKS_FIELD_NUMBER: _ClassVar[int]
    page: str
    title: str
    blocks: _containers.RepeatedCompositeFieldContainer[BlockInfo]
    def __init__(self, page: _Optional[str] = ..., title: _Optional[str] = ..., blocks: _Optional[_Iterable[_Union[BlockInfo, _Mapping]]] = ...) -> None: ...

class Tag(_message.Message):
    __slots__ = ("name", "count")
    NAME_FIELD_NUMBER: _ClassVar[int]
    COUNT_FIELD_NUMBER: _ClassVar[int]
    name: str
    count: int
    def __init__(self, name: _Optional[str] = ..., count: _Optional[int] = ...) -> None: ...

class Hit(_message.Message):
    __slots__ = ("id", "page", "kind", "text")
    ID_FIELD_NUMBER: _ClassVar[int]
    PAGE_FIELD_NUMBER: _ClassVar[int]
    KIND_FIELD_NUMBER: _ClassVar[int]
    TEXT_FIELD_NUMBER: _ClassVar[int]
    id: str
    page: str
    kind: NodeKind
    text: str
    def __init__(self, id: _Optional[str] = ..., page: _Optional[str] = ..., kind: _Optional[_Union[NodeKind, str]] = ..., text: _Optional[str] = ...) -> None: ...

class Change(_message.Message):
    __slots__ = ("seq", "at_ms", "actor", "cause", "edit", "batch", "op", "node")
    SEQ_FIELD_NUMBER: _ClassVar[int]
    AT_MS_FIELD_NUMBER: _ClassVar[int]
    ACTOR_FIELD_NUMBER: _ClassVar[int]
    CAUSE_FIELD_NUMBER: _ClassVar[int]
    EDIT_FIELD_NUMBER: _ClassVar[int]
    BATCH_FIELD_NUMBER: _ClassVar[int]
    OP_FIELD_NUMBER: _ClassVar[int]
    NODE_FIELD_NUMBER: _ClassVar[int]
    seq: int
    at_ms: int
    actor: str
    cause: ChangeCause
    edit: str
    batch: int
    op: OpKind
    node: str
    def __init__(self, seq: _Optional[int] = ..., at_ms: _Optional[int] = ..., actor: _Optional[str] = ..., cause: _Optional[_Union[ChangeCause, str]] = ..., edit: _Optional[str] = ..., batch: _Optional[int] = ..., op: _Optional[_Union[OpKind, str]] = ..., node: _Optional[str] = ...) -> None: ...

class OutlineBlock(_message.Message):
    __slots__ = ("content", "collapsed", "properties", "children")
    class PropertiesEntry(_message.Message):
        __slots__ = ("key", "value")
        KEY_FIELD_NUMBER: _ClassVar[int]
        VALUE_FIELD_NUMBER: _ClassVar[int]
        key: str
        value: _property_pb2.PropertyValue
        def __init__(self, key: _Optional[str] = ..., value: _Optional[_Union[_property_pb2.PropertyValue, _Mapping]] = ...) -> None: ...
    CONTENT_FIELD_NUMBER: _ClassVar[int]
    COLLAPSED_FIELD_NUMBER: _ClassVar[int]
    PROPERTIES_FIELD_NUMBER: _ClassVar[int]
    CHILDREN_FIELD_NUMBER: _ClassVar[int]
    content: str
    collapsed: bool
    properties: _containers.MessageMap[str, _property_pb2.PropertyValue]
    children: _containers.RepeatedCompositeFieldContainer[OutlineBlock]
    def __init__(self, content: _Optional[str] = ..., collapsed: _Optional[bool] = ..., properties: _Optional[_Mapping[str, _property_pb2.PropertyValue]] = ..., children: _Optional[_Iterable[_Union[OutlineBlock, _Mapping]]] = ...) -> None: ...

class Position(_message.Message):
    __slots__ = ("first", "last", "index", "before", "after")
    FIRST_FIELD_NUMBER: _ClassVar[int]
    LAST_FIELD_NUMBER: _ClassVar[int]
    INDEX_FIELD_NUMBER: _ClassVar[int]
    BEFORE_FIELD_NUMBER: _ClassVar[int]
    AFTER_FIELD_NUMBER: _ClassVar[int]
    first: bool
    last: bool
    index: int
    before: str
    after: str
    def __init__(self, first: _Optional[bool] = ..., last: _Optional[bool] = ..., index: _Optional[int] = ..., before: _Optional[str] = ..., after: _Optional[str] = ...) -> None: ...
